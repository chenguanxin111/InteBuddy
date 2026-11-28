// 托盘图标与菜单：关闭窗口后应用继续驻留在此

use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager};

pub fn create(app: &AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    let open = MenuItem::with_id(app, "open", "打开主界面", true, None::<&str>)?;
    let run_all = MenuItem::with_id(app, "run_all", "立即执行全部", true, None::<&str>)?;
    let pause_all = MenuItem::with_id(app, "pause_all", "暂停全部任务", true, None::<&str>)?;
    let resume_all = MenuItem::with_id(app, "resume_all", "恢复全部任务", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "退出", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &run_all, &pause_all, &resume_all, &quit])?;

    let mut builder = TrayIconBuilder::with_id("main")
        .tooltip("InteBuddy")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "open" => show_main(app),
            "quit" => {
                crate::logging::info("用户从托盘退出");
                app.exit(0);
            }
            "run_all" => {
                crate::logging::info("托盘：立即执行全部任务");
                let handle = app.clone();
                tauri::async_runtime::spawn(async move {
                    let (ids, cfg) = {
                        let state = handle.state::<crate::AppState>();
                        let Ok(conn) = state.db.lock() else {
                            return;
                        };
                        let ids = crate::tasks::active_ids(&conn).unwrap_or_default();
                        (ids, crate::settings::load_llm(&conn))
                    };

                    let db = handle.state::<crate::AppState>().db.clone();
                    let mut ready = 0usize;
                    let mut last_brief: Option<i64> = None;
                    for id in ids {
                        if crate::runner::is_task_running(id) {
                            crate::logging::info(&format!(
                                "任务 #{id} 正在执行中，跳过本轮重复触发"
                            ));
                            continue;
                        }
                        match crate::runner::run_task(&db, &cfg, id, Some(&handle), "manual").await
                        {
                            Ok(summary) => {
                                ready += 1;
                                last_brief = Some(summary.brief.id);
                            }
                            Err(e) => {
                                crate::logging::warn(&format!("托盘执行任务 #{id} 失败: {e}"));
                            }
                        }
                    }
                    if ready > 0 {
                        crate::scheduler::notify(&handle, ready, last_brief);
                    }
                });
            }
            "pause_all" => {
                let state = app.state::<crate::AppState>();
                if let Ok(conn) = state.db.lock() {
                    match crate::tasks::set_all_status(&conn, "paused") {
                        Ok(count) => {
                            crate::logging::info(&format!("托盘：已暂停 {count} 个任务"));
                            let _ = app.emit("tasks://changed", ());
                        }
                        Err(e) => crate::logging::warn(&format!("暂停全部任务失败: {e}")),
                    }
                }
            }
            "resume_all" => {
                let state = app.state::<crate::AppState>();
                if let Ok(conn) = state.db.lock() {
                    match crate::tasks::set_all_status(&conn, "active") {
                        Ok(count) => {
                            crate::logging::info(&format!("托盘：已恢复 {count} 个任务"));
                            let _ = app.emit("tasks://changed", ());
                        }
                        Err(e) => crate::logging::warn(&format!("恢复全部任务失败: {e}")),
                    }
                }
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                toggle_main(tray.app_handle());
            }
        });

    if let Some(icon) = app.default_window_icon().cloned() {
        builder = builder.icon(icon);
    }

    builder.build(app)?;
    crate::logging::info("托盘图标已创建");
    Ok(())
}

fn show_main(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

fn toggle_main(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        match window.is_visible() {
            Ok(true) => {
                let _ = window.hide();
            }
            _ => show_main(app),
        }
    }
}
