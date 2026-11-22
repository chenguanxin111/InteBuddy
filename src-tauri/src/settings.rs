// 本地设置读写：当前用于 LLM 服务配置，后续可扩展通知、时间窗等

use rusqlite::{params, Connection, OptionalExtension};

pub const DEFAULT_BASE_URL: &str = "https://api.deepseek.com/v1";
pub const DEFAULT_MODEL: &str = "deepseek-chat";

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
