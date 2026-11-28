// SQLite 初始化：在应用数据目录创建 intebuddy.db 并建表

use std::fs::create_dir_all;

use rusqlite::Connection;
use tauri::{AppHandle, Manager};

const SCHEMA: &str = include_str!("schema.sql");

/// 打开数据库、建表并返回连接，由调用方放进应用状态。
pub fn init(app: &AppHandle) -> Result<Connection, Box<dyn std::error::Error>> {
    let dir = app.path().app_data_dir()?;
    create_dir_all(&dir)?;

    let path = dir.join("intebuddy.db");
    let conn = Connection::open(&path)?;
    conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON;")?;
    conn.execute_batch(SCHEMA)?;

    // 兼容早期数据库：M2 为 tasks 增加 sources 字段，已存在时忽略错误
    let _ = conn.execute("ALTER TABLE tasks ADD COLUMN sources TEXT", []);
    // M4：反馈记录聚合目标
    let _ = conn.execute("ALTER TABLE feedbacks ADD COLUMN target TEXT", []);
    // M7：批注动作类型
    let _ = conn.execute("ALTER TABLE annotations ADD COLUMN action TEXT", []);
    // M8：每周执行星期、简报关联执行记录
    let _ = conn.execute("ALTER TABLE tasks ADD COLUMN freq_days TEXT", []);
    let _ = conn.execute("ALTER TABLE briefs ADD COLUMN run_id INTEGER", []);
    // 2.2B：对话消息上的确认提案（老库平滑升级，已存在时忽略错误）
    let _ = conn.execute(
        "ALTER TABLE chat_messages ADD COLUMN proposals_json TEXT",
        [],
    );
    // 3.1A：任务级自然语言品味记忆（NULL=全局，非空=任务专属；老库平滑升级，已存在时忽略错误）
    let _ = conn.execute("ALTER TABLE preferences ADD COLUMN task_id INTEGER", []);
    let _ = conn.execute("ALTER TABLE preferences ADD COLUMN rule_text TEXT", []);
    let _ = conn.execute(
        "ALTER TABLE preferences ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0",
        [],
    );
    let _ = conn.execute(
        "ALTER TABLE preferences ADD COLUMN paused INTEGER NOT NULL DEFAULT 0",
        [],
    );
    let _ = conn.execute("ALTER TABLE feedbacks ADD COLUMN task_id INTEGER", []);
    // 3.2A：结构化监控规格（自然语言目标 + 关注维度），老库平滑升级，已存在时忽略错误
    let _ = conn.execute(
        "ALTER TABLE tasks ADD COLUMN goal TEXT NOT NULL DEFAULT ''",
        [],
    );
    let _ = conn.execute("ALTER TABLE tasks ADD COLUMN angles TEXT", []);
    // 执行过程可观测性：runs 表持久化本轮 Agent 动态轨迹（老库平滑升级，已存在时忽略错误）
    let _ = conn.execute("ALTER TABLE runs ADD COLUMN trace_json TEXT", []);

    // 修正历史预置源地址（例如 36 氪 v1 的非 www 地址会返回 HTML 挑战页）
    let _ = crate::providers::rss::migrate_legacy_urls(&conn);

    // 首次启动且订阅列表为空时，预置一批高价值公开 RSS 源供开箱使用与 Agent 选择（仅执行一次，删除后不复活）
    if let Ok(seeded) = crate::providers::rss::seed_preset_feeds_once(&conn) {
        if seeded > 0 {
            crate::logging::info(&format!("已预置 {seeded} 个默认 RSS 情报源"));
        }
    }

    crate::logging::info(&format!("数据库就绪: {}", path.display()));
    Ok(conn)
}
