// 后台调度：网络连通优先于任务触发时间；到期任务在联网后立即执行并重算下次时间

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use rusqlite::{Connection, params};
use tauri::{AppHandle, Emitter, Manager};

use crate::AppState;

/// 并发探测的中国大陆 + 全球轻量连通性端点（任意一路收到 HTTP 响应即判定网络已畅通）
const NETWORK_PROBE_ENDPOINTS: &[(&str, bool)] = &[
    // (url, use_head)
    ("http://connect.rom.miui.com/generate_204", false),
    ("https://www.baidu.com/favicon.ico", true),
    ("https://www.cloudflare.com/cdn-cgi/trace", true),
];

fn probe_client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(4))
            .redirect(reqwest::redirect::Policy::none())
            .user_agent("InteBuddy/0.1 (connectivity-check)")
            .build()
            .expect("构建网络连通性探测客户端失败")
    })
}

/// 轻量网络连通性检查：并发探测多路国内外端点，任意一路连通即立即返回 true。
/// 仅在有到期任务或到期时刻表条目时调用，空闲周期零网络开销。
pub async fn is_network_online() -> bool {
    let client = probe_client().clone();
    let mut join_set = tokio::task::JoinSet::new();
    for &(url, use_head) in NETWORK_PROBE_ENDPOINTS {
        let client = client.clone();
        join_set.spawn(async move {
            let req = if use_head {
                client.head(url)
            } else {
                client.get(url)
            };
            req.send().await.is_ok()
        });
    }
    while let Some(joined) = join_set.join_next().await {
        if matches!(joined, Ok(true)) {
            join_set.abort_all();
            return true;
        }
    }
    false
}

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

    let mut offline_waiting = false;
    loop {
        tick(&app, &mut offline_waiting).await;
        // 有到期任务在等网时缩短轮询间隔至 10 秒，连上网后尽快补跑；常态每 30 秒检查一次
        let wait_secs = if offline_waiting { 10 } else { 30 };
        tokio::time::sleep(Duration::from_secs(wait_secs)).await;
    }
}

async fn tick(app: &AppHandle, offline_waiting: &mut bool) {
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
        *offline_waiting = false;
        return;
    }

    // 网络畅通优先级高于任务触发时间：离线时不消耗触发计划、不推进 next_run_at，待联网后立即补跑
    if !is_network_online().await {
        if !*offline_waiting {
            crate::logging::info(&format!(
                "检测到 {} 个到期监控任务，当前网络未连通，将等待网络畅通后再自动执行",
                ids.len()
            ));
            *offline_waiting = true;
        }
        return;
    }
    if *offline_waiting {
        crate::logging::info(&format!(
            "网络已连通，开始补执行 {} 个待触发的监控任务",
            ids.len()
        ));
        *offline_waiting = false;
    }

    let db: Arc<std::sync::Mutex<Connection>> = app.state::<AppState>().db.clone();
    let mut ready = 0usize;
    let mut last_brief: Option<i64> = None;

    for (index, id) in ids.into_iter().enumerate() {
        if index > 0 && !is_network_online().await {
            crate::logging::info("监控任务批执行期间检测到网络断开，剩余任务保留计划等待恢复联网");
            *offline_waiting = true;
            break;
        }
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
            Err(e) => {
                crate::logging::warn(&format!("定时任务 #{id} 执行失败: {e}"));
                // 若失败时网络已断，不推进 next_run_at，等恢复联网后再补执行
                if e != crate::runner::TASK_CANCELLED_MSG && !is_network_online().await {
                    crate::logging::info(&format!(
                        "任务 #{id} 执行期间网络中断，保留触发计划待联网后重试"
                    ));
                    *offline_waiting = true;
                    break;
                }
            }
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

/// 单任务执行完成通知（用于手动执行完成后弹窗提醒，点击直达对应简报）
pub(crate) fn notify_single(app: &AppHandle, task_name: &str, included: usize, brief_id: i64) {
    use tauri_plugin_notification::NotificationExt;

    let body = if included > 0 {
        format!("「{task_name}」简报已生成（入选 {included} 条），点击查看")
    } else {
        format!("「{task_name}」执行完成，本期暂无新增入选内容")
    };

    let builder = app
        .notification()
        .builder()
        .title("InteBuddy")
        .body(body)
        .extra("briefId", brief_id);

    if let Err(e) = builder.show() {
        crate::logging::warn(&format!("单任务完成通知发送失败: {e}"));
    } else {
        crate::logging::info(&format!("已发送单任务完成通知（简报 #{brief_id}）"));
    }
}

// ---------- 1.3B 追踪清单调度：900 秒独立 tick ----------

/// 启动追踪清单调度：先等 60 秒避开冷启动，常态每 15 分钟运行；离线待核验时 30 秒重试探测
pub fn spawn_watchlist(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(60)).await;
        let mut offline_waiting = false;
        loop {
            watchlist_tick(&app, &mut offline_waiting).await;
            let wait_secs = if offline_waiting { 30 } else { 900 };
            tokio::time::sleep(Duration::from_secs(wait_secs)).await;
        }
    });
}

async fn watchlist_tick(app: &AppHandle, offline_waiting: &mut bool) {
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

    let (cfg, configs, items, bound_rss_map) = {
        let Ok(conn) = db.lock() else { return };
        let cfg = crate::settings::load_llm(&conn);
        let configs = crate::providers::load_configs(&conn);
        let now = chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
        let items = watchlist::store::select_due_items(&conn, &now, 5, None).unwrap_or_default();
        let mut bound_rss_map: std::collections::HashMap<i64, Vec<crate::providers::rss::RssFeed>> =
            std::collections::HashMap::new();
        for item in &items {
            bound_rss_map
                .entry(item.watchlist_id)
                .or_insert_with(|| watchlist::bound_rss_feeds_for_watchlist(&conn, item.watchlist_id));
        }
        (cfg, configs, items, bound_rss_map)
    };

    let has_any_bound_rss = bound_rss_map.values().any(|feeds| !feeds.is_empty());
    if items.is_empty() {
        *offline_waiting = false;
        crate::logging::info("追踪清单本轮无到期条目");
    } else if cfg.api_key.trim().is_empty() {
        *offline_waiting = false;
        crate::logging::warn("未配置大模型 API Key，跳过追踪清单自动核验");
    } else if probe::available_search_sources(&configs, has_any_bound_rss).is_empty() {
        *offline_waiting = false;
        // 没配置联网搜索源时只记一条警告，不逐条刷屏
        crate::logging::warn("未启用可用联网搜索源，跳过追踪清单自动核验");
    } else if !is_network_online().await {
        // 离线时不执行核验也不触发 6 小时失败退避，待网络连通后尽快补核验
        if !*offline_waiting {
            crate::logging::info(&format!(
                "时刻表有 {} 项待核验，当前网络未连通，将等待网络畅通后再自动核验",
                items.len()
            ));
            *offline_waiting = true;
        }
    } else {
        if *offline_waiting {
            crate::logging::info(&format!(
                "网络已连通，开始补核验 {} 项到期时刻表条目",
                items.len()
            ));
            *offline_waiting = false;
        }
        // 批内按清单一次性预拉绑定 RSS 源，5 条共享缓存避免重复抓取
        let mut rss_pools: std::collections::HashMap<i64, Vec<crate::items::NewItem>> =
            std::collections::HashMap::new();
        if configs.get("rss").map(|c| c.enabled).unwrap_or(false) {
            for (wl_id, feeds) in &bound_rss_map {
                if !feeds.is_empty() {
                    rss_pools.insert(*wl_id, watchlist::prefetch_rss_pool(feeds).await);
                }
            }
        }
        let total = items.len();
        for (index, item) in items.into_iter().enumerate() {
            if index > 0 && !is_network_online().await {
                crate::logging::info("时刻表核验期间网络断开，暂停本批等待恢复联网");
                *offline_waiting = true;
                break;
            }
            let rss_pool = rss_pools.get(&item.watchlist_id).map(|v| v.as_slice());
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
            match watchlist::probe_and_persist_with_rss_pool(
                &db,
                &cfg,
                &configs,
                item.clone(),
                rss_pool,
            )
            .await
            {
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
                    if !is_network_online().await {
                        crate::logging::info(&format!(
                            "追踪核验 #{} 期间网络中断，不触发退避，待联网后重试",
                            item.id
                        ));
                        *offline_waiting = true;
                        break;
                    }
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
        format!("「{}」今天到期/截止，请立即处理", item.name)
    } else {
        format!("「{}」距目标截止日还有 {} 天，请尽快处理", item.name, days)
    };
    let builder = app
        .notification()
        .builder()
        .title("InteBuddy · 时刻表提醒")
        .body(body)
        .extra("watchlistId", item.watchlist_id)
        .extra("itemId", item.id);
    if let Err(e) = builder.show() {
        crate::logging::warn(&format!("时刻表提醒发送失败: {e}"));
    } else {
        crate::logging::info(&format!("已发送时刻表提醒 #{}", item.id));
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
