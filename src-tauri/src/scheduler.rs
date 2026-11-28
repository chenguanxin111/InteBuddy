// 后台调度：每 30 秒检查到期任务，执行后重算下次时间并合并通知

use std::sync::Arc;
use std::time::Duration;

use rusqlite::{Connection, params};
use tauri::{AppHandle, Emitter, Manager};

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
        if crate::runner::is_task_running(id) {
            crate::logging::info(&format!("任务 #{id} 正在执行中，跳过本轮重复触发"));
            continue;
        }
        match crate::runner::run_task(&db, &cfg, id, Some(app), "scheduled").await {
            Ok(summary) => {
                ready += 1;
                last_brief = Some(summary.brief.id);
                crate::logging::info(&format!("定时任务 #{id} 执行完成"));
            }
            Err(e) if e == crate::runner::TASK_ALREADY_RUNNING_MSG => {
                crate::logging::info(&format!("任务 #{id} 正在执行中，跳过本轮重复触发"));
                continue;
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
        let _ = app.emit("tasks://changed", ());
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

pub(crate) fn notify(app: &AppHandle, count: usize, brief_id: Option<i64>) {
    use tauri_plugin_notification::NotificationExt;

    let body = if count == 1 {
        "1 份新简报已生成，点击查看".to_string()
    } else {
        format!("{count} 份新简报已生成，点击查看最新一份")
    };

    let mut builder = app.notification().builder().title("InteBuddy").body(body);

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

// ---------- 1.3B 追踪清单调度：900 秒独立 tick ----------

/// 启动追踪清单调度：先等 60 秒避开冷启动，再按 15 分钟运行
pub fn spawn_watchlist(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(60)).await;
        let mut ticker = tokio::time::interval(Duration::from_secs(900));
        loop {
            ticker.tick().await;
            watchlist_tick(&app).await;
        }
    });
}

async fn watchlist_tick(app: &AppHandle) {
    use crate::watchlist::{self, probe};

    let (db, lock) = {
        let state = app.state::<AppState>();
        (state.db.clone(), state.watchlist_lock.clone())
    };
    let today = chrono::Local::now().date_naive();

    // ① 纯本地日历刷新，不联网
    watchlist::refresh_schedule(&db, today);

    // ② 批次核验：进程内互斥，进程内已有一轮则跳过
    let Ok(_guard) = lock.try_lock() else {
        crate::logging::info("已有追踪核验在执行，跳过本轮自动批处理");
        return;
    };

    let (cfg, configs, items) = {
        let Ok(conn) = db.lock() else { return };
        let cfg = crate::settings::load_llm(&conn);
        let configs = crate::providers::load_configs(&conn);
        let now = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
        let items = watchlist::store::select_due_items(&conn, &now, 5, None).unwrap_or_default();
        (cfg, configs, items)
    };

    if items.is_empty() {
        crate::logging::info("追踪清单本轮无到期条目");
    } else if cfg.api_key.trim().is_empty() {
        crate::logging::warn("未配置大模型 API Key，跳过追踪清单自动核验");
    } else if probe::available_search_sources(&configs).is_empty() {
        // 没配置联网搜索源时只记一条警告，不逐条刷屏
        crate::logging::warn("未启用可用联网搜索源，跳过追踪清单自动核验");
    } else {
        let total = items.len();
        for (index, item) in items.into_iter().enumerate() {
            emit_watchlist_progress(
                app,
                item.watchlist_id,
                item.id,
                index,
                total,
                &item.name,
                "正在核验",
                false,
            );
            match watchlist::probe_and_persist(&db, &cfg, &configs, item.clone()).await {
                Ok(outcome) => {
                    crate::logging::info(&format!("追踪核验 #{} 完成: {}", item.id, outcome.state));
                    emit_watchlist_progress(
                        app,
                        item.watchlist_id,
                        item.id,
                        index + 1,
                        total,
                        &item.name,
                        "核验完成",
                        index + 1 == total,
                    );
                }
                Err(e) => {
                    crate::logging::warn(&format!("追踪核验 #{} 失败: {e}", item.id));
                    watchlist::backoff_failed(&db, item.id);
                    emit_watchlist_progress(
                        app,
                        item.watchlist_id,
                        item.id,
                        index + 1,
                        total,
                        &item.name,
                        "核验失败，6 小时后重试",
                        index + 1 == total,
                    );
                }
            }
        }
    }

    // ③ 截止阶梯提醒
    remind_watchlist(app, &db, today);
}

/// 阶梯提醒：只有严格升级才发；静默时段不发也不消耗阶梯
fn remind_watchlist(
    app: &AppHandle,
    db: &std::sync::Arc<std::sync::Mutex<Connection>>,
    today: chrono::NaiveDate,
) {
    use crate::watchlist::{state_machine, store};

    let (items, quiet) = {
        let Ok(conn) = db.lock() else { return };
        let scheduler = crate::settings::scheduler_settings(&conn);
        use chrono::Timelike;
        let quiet = crate::settings::is_quiet_hour(&scheduler, chrono::Local::now().hour());
        let items = store::list_active_items(&conn).unwrap_or_default();
        (items, quiet)
    };

    for item in items {
        if item.priority == "P2" {
            continue;
        }
        let Some(deadline) = state_machine::parse_date(item.exact_deadline.as_deref()) else {
            continue;
        };
        let days = (deadline - today).num_days();
        if days < 0 {
            continue;
        }
        let stage = state_machine::current_stage(today, deadline);
        if stage == 0 || !state_machine::should_remind(stage, item.reminded_stage) {
            continue;
        }
        if quiet {
            continue;
        }
        notify_watchlist_deadline(app, &item, days);
        if let Ok(conn) = db.lock() {
            let _ = store::set_reminded_stage(&conn, item.id, stage);
        }
    }
}

fn notify_watchlist_deadline(
    app: &AppHandle,
    item: &crate::watchlist::store::WatchlistItemRow,
    days: i64,
) {
    use tauri_plugin_notification::NotificationExt;
    if days < 0 {
        return;
    }
    let body = if days == 0 {
        format!("「{}」今天报名截止，请立即处理", item.name)
    } else {
        format!("「{}」距报名截止还有 {} 天，请尽快处理", item.name, days)
    };
    let builder = app
        .notification()
        .builder()
        .title("InteBuddy · 赛事提醒")
        .body(body)
        .extra("watchlistId", item.watchlist_id)
        .extra("itemId", item.id);
    if let Err(e) = builder.show() {
        crate::logging::warn(&format!("赛事提醒发送失败: {e}"));
    } else {
        crate::logging::info(&format!("已发送赛事提醒 #{}", item.id));
    }
}

fn emit_watchlist_progress(
    app: &AppHandle,
    watchlist_id: i64,
    item_id: i64,
    current: usize,
    total: usize,
    item_name: &str,
    detail: &str,
    done: bool,
) {
    let payload = serde_json::json!({
        "watchlistId": watchlist_id,
        "itemId": item_id,
        "current": current,
        "total": total,
        "itemName": item_name,
        "detail": detail,
        "done": done,
    });
    let _ = app.emit("watchlist://progress", payload);
}
