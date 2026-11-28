// Windows 开机自启动管理：通过当前用户注册表 HKCU\...\Run 写入/清理启动项
// 开发调试模式（debug_assertions）只持久化偏好，不把 target/debug/intebuddy.exe 写入系统启动项。

pub const AUTOSTART_ARG: &str = "--autostart";

#[cfg(target_os = "windows")]
const REG_RUN_PATH: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
#[cfg(target_os = "windows")]
const REG_VALUE_NAME: &str = "InteBuddy";

/// 本次启动是否由系统开机自启动拉起
pub fn is_launched_via_autostart() -> bool {
    std::env::args().any(|arg| arg == AUTOSTART_ARG)
}

/// 当前运行环境是否为开发调试构建
pub fn is_dev_mode() -> bool {
    cfg!(debug_assertions)
}

/// 按设置同步系统开机自启动状态；返回是否真正写入/更新了系统启动项。
pub fn sync_os_autostart(enabled: bool) -> Result<bool, String> {
    if is_dev_mode() {
        crate::logging::info(&format!(
            "开发调试模式下已保存开机自启动偏好（enabled={enabled}），打包安装后将自动同步到系统启动项"
        ));
        return Ok(false);
    }

    #[cfg(target_os = "windows")]
    {
        use std::io::ErrorKind;
        use winreg::RegKey;
        use winreg::enums::{HKEY_CURRENT_USER, KEY_WRITE};

        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let (run_key, _) = hkcu
            .create_subkey_with_flags(REG_RUN_PATH, KEY_WRITE)
            .map_err(|e| format!("打开 Windows 启动项注册表失败: {e}"))?;

        if enabled {
            let exe = std::env::current_exe()
                .map_err(|e| format!("获取当前应用路径失败: {e}"))?;
            let command = format!("\"{}\" {}", exe.display(), AUTOSTART_ARG);
            run_key
                .set_value(REG_VALUE_NAME, &command)
                .map_err(|e| format!("写入开机自启动注册表失败: {e}"))?;
            crate::logging::info(&format!("已启用 Windows 开机自启动: {command}"));
        } else {
            match run_key.delete_value(REG_VALUE_NAME) {
                Ok(()) => crate::logging::info("已关闭 Windows 开机自启动"),
                Err(e) if e.kind() == ErrorKind::NotFound => {
                    crate::logging::info("Windows 开机自启动项原本不存在，已保持关闭");
                }
                Err(e) => return Err(format!("移除开机自启动注册表失败: {e}")),
            }
        }
        Ok(true)
    }

    #[cfg(not(target_os = "windows"))]
    {
        let _ = enabled;
        Ok(false)
    }
}
