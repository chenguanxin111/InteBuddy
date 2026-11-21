// 简单文件日志：写入应用日志目录下的 intebuddy.log
// 说明：M0 只做最小可用实现，后续如需要再替换为 log crate。

use std::fs::{create_dir_all, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

use tauri::{AppHandle, Manager};

static LOG_PATH: Mutex<Option<PathBuf>> = Mutex::new(None);

pub fn init(app: &AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    let dir = app.path().app_log_dir()?;
    create_dir_all(&dir)?;
    let path = dir.join("intebuddy.log");
    *LOG_PATH.lock().unwrap() = Some(path);
    Ok(())
}

pub fn info(msg: &str) {
    let _ = write("INFO", msg);
}

#[allow(dead_code)]
pub fn warn(msg: &str) {
    let _ = write("WARN", msg);
}

fn write(level: &str, msg: &str) -> std::io::Result<()> {
    let guard = LOG_PATH.lock().unwrap();
    if let Some(path) = guard.as_ref() {
        let mut file = OpenOptions::new().create(true).append(true).open(path)?;
        writeln!(
            file,
            "[{}] [{}] {}",
            chrono::Local::now().format("%Y-%m-%d %H:%M:%S"),
            level,
            msg
        )?;
    }
    Ok(())
}
