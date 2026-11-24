// 本地设置读写：当前用于 LLM 服务配置，后续可扩展通知、时间窗等

use rusqlite::{params, Connection, OptionalExtension};

pub const DEFAULT_BASE_URL: &str = "https://api.deepseek.com/v1";
pub const DEFAULT_MODEL: &str = "deepseek-chat";

#[derive(Clone)]
pub struct LlmConfig {
    pub base_url: String,
    pub model: String,
    pub api_key: String,
}

pub fn get(conn: &Connection, key: &str) -> Option<String> {
    conn.query_row(
        "SELECT value FROM settings WHERE key = ?1",
        params![key],
        |row| row.get(0),
    )
    .optional()
    .ok()
    .flatten()
}

pub fn set(conn: &Connection, key: &str, value: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO settings (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )?;
    Ok(())
}

/// 读取 LLM 配置：数据库优先，其次环境变量，最后用默认值。
pub fn load_llm(conn: &Connection) -> LlmConfig {
    let base_url = get(conn, "llm.baseUrl")
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_BASE_URL.to_string());
    let model = get(conn, "llm.model")
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_MODEL.to_string());
    let api_key = get(conn, "llm.apiKey")
        .filter(|s| !s.trim().is_empty())
        .or_else(|| crate::config::secret("LLM_API_KEY"))
        .or_else(|| crate::config::secret("DEEPSEEK_API_KEY"))
        .unwrap_or_default();

    LlmConfig {
        base_url,
        model,
        api_key,
    }
}

pub fn llm_supports_vision(conn: &Connection) -> bool {
    get(conn, "llm.supportsVision")
        .map(|value| value == "true" || value == "1")
        .unwrap_or(false)
}

/// 用户个人背景提示（供追踪清单预分级与后续画像使用）
pub fn profile_hint(conn: &Connection) -> String {
    get(conn, "profile.hint").unwrap_or_default()
}

pub fn set_profile_hint(conn: &Connection, value: &str) -> rusqlite::Result<()> {
    set(conn, "profile.hint", value.trim())
}

/// 简报探索位开关：默认开启
pub fn brief_exploration_enabled(conn: &Connection) -> bool {
    get(conn, "brief.explorationEnabled")
        .map(|value| value == "true" || value == "1")
        .unwrap_or(true)
}

/// 知乎 Access Secret：SQLite 优先，其次环境变量 / .env.local
pub fn zhihu_secret(conn: &Connection) -> Option<String> {
    get(conn, "zhihu.accessSecret")
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .or_else(|| crate::config::secret("ZHIHU_ACCESS_SECRET"))
}

#[derive(Debug, Clone)]
pub struct SchedulerSettings {
    pub quiet_enabled: bool,
    pub quiet_start: u32,
    pub quiet_end: u32,
}

impl Default for SchedulerSettings {
    fn default() -> Self {
        Self {
            quiet_enabled: true,
            quiet_start: 22,
            quiet_end: 8,
        }
    }
}

pub fn scheduler_settings(conn: &Connection) -> SchedulerSettings {
    let defaults = SchedulerSettings::default();
    SchedulerSettings {
        quiet_enabled: get(conn, "scheduler.quietEnabled")
            .map(|value| value == "true" || value == "1")
            .unwrap_or(defaults.quiet_enabled),
        quiet_start: get(conn, "scheduler.quietStart")
            .and_then(|value| value.parse().ok())
            .filter(|hour| *hour <= 23)
            .unwrap_or(defaults.quiet_start),
        quiet_end: get(conn, "scheduler.quietEnd")
            .and_then(|value| value.parse().ok())
            .filter(|hour| *hour <= 23)
            .unwrap_or(defaults.quiet_end),
    }
}

pub fn save_scheduler_settings(
    conn: &Connection,
    enabled: bool,
    start: u32,
    end: u32,
) -> rusqlite::Result<()> {
    set(conn, "scheduler.quietEnabled", if enabled { "true" } else { "false" })?;
    set(conn, "scheduler.quietStart", &start.min(23).to_string())?;
    set(conn, "scheduler.quietEnd", &end.min(23).to_string())?;
    Ok(())
}

/// 判断某个小时是否落在静默时段内（支持跨午夜）
pub fn is_quiet_hour(settings: &SchedulerSettings, hour: u32) -> bool {
    if !settings.quiet_enabled || settings.quiet_start == settings.quiet_end {
        return false;
    }
    if settings.quiet_start < settings.quiet_end {
        hour >= settings.quiet_start && hour < settings.quiet_end
    } else {
        hour >= settings.quiet_start || hour < settings.quiet_end
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quiet_window_handles_cross_midnight() {
        let settings = SchedulerSettings {
            quiet_enabled: true,
            quiet_start: 22,
            quiet_end: 8,
        };
        assert!(is_quiet_hour(&settings, 22));
        assert!(is_quiet_hour(&settings, 3));
        assert!(!is_quiet_hour(&settings, 8));
        assert!(!is_quiet_hour(&settings, 15));
    }

    #[test]
    fn disabled_quiet_window_never_quiets() {
        let settings = SchedulerSettings {
            quiet_enabled: false,
            quiet_start: 22,
            quiet_end: 8,
        };
        assert!(!is_quiet_hour(&settings, 23));
    }
}
