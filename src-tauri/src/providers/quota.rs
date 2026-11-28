// 供应商三级配额管理台账：月度总额度 / 每日软上限 / 单次任务每源上限
// 数据存于 provider_usage 表，策略覆写存于 settings 表（0 表示不限制）。

use rusqlite::{Connection, OptionalExtension, params};

use crate::settings;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QuotaPolicy {
    pub monthly_quota: u32,
    pub daily_quota: u32,
    pub per_task_limit: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QuotaUsage {
    pub daily_used: u32,
    pub monthly_used: u32,
    pub daily_remaining: Option<u32>,
    pub monthly_remaining: Option<u32>,
}

/// 当前本地日期（YYYY-MM-DD）
pub fn local_today() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

/// 是否属于默认受配额约束的搜索 API（用于设置页展示与扣减口径区分）
pub fn is_metered(provider_id: &str) -> bool {
    matches!(provider_id, "brightdata" | "tavily" | "exa")
}

/// 各供应商默认三级配额策略（0 表示不限制）
pub fn default_policy(provider_id: &str) -> QuotaPolicy {
    match provider_id {
        "brightdata" => QuotaPolicy {
            monthly_quota: 5000,
            daily_quota: 160,
            per_task_limit: 3,
        },
        "tavily" => QuotaPolicy {
            monthly_quota: 1000,
            daily_quota: 35,
            per_task_limit: 3,
        },
        "exa" => QuotaPolicy {
            monthly_quota: 500,
            daily_quota: 20,
            per_task_limit: 3,
        },
        _ => QuotaPolicy {
            monthly_quota: 0,
            daily_quota: 0,
            per_task_limit: 0,
        },
    }
}

fn monthly_key(id: &str) -> String {
    format!("provider.{id}.monthlyQuota")
}

fn daily_key(id: &str) -> String {
    format!("provider.{id}.dailyQuota")
}

fn per_task_key(id: &str) -> String {
    format!("provider.{id}.perTaskLimit")
}

pub fn load_policy(conn: &Connection, provider_id: &str) -> QuotaPolicy {
    let defaults = default_policy(provider_id);
    let read_u32 = |key: String, fallback: u32| -> u32 {
        settings::get(conn, &key)
            .and_then(|raw| raw.trim().parse::<u32>().ok())
            .unwrap_or(fallback)
    };
    QuotaPolicy {
        monthly_quota: read_u32(monthly_key(provider_id), defaults.monthly_quota),
        daily_quota: read_u32(daily_key(provider_id), defaults.daily_quota),
        per_task_limit: read_u32(per_task_key(provider_id), defaults.per_task_limit),
    }
}

pub fn save_policy(
    conn: &Connection,
    provider_id: &str,
    monthly_quota: Option<u32>,
    daily_quota: Option<u32>,
    per_task_limit: Option<u32>,
) -> rusqlite::Result<()> {
    if let Some(value) = monthly_quota {
        settings::set(conn, &monthly_key(provider_id), &value.to_string())?;
    }
    if let Some(value) = daily_quota {
        settings::set(conn, &daily_key(provider_id), &value.to_string())?;
    }
    if let Some(value) = per_task_limit {
        settings::set(conn, &per_task_key(provider_id), &value.to_string())?;
    }
    Ok(())
}

/// 读取指定日期（YYYY-MM-DD）的今日已用、当月累计已用与日/月剩余额度
pub fn usage_on_day(conn: &Connection, provider_id: &str, today: &str) -> QuotaUsage {
    let policy = load_policy(conn, provider_id);
    let daily_used: u32 = conn
        .query_row(
            "SELECT count FROM provider_usage WHERE provider_id = ?1 AND day = ?2",
            params![provider_id, today],
            |row| row.get::<_, i64>(0),
        )
        .optional()
        .ok()
        .flatten()
        .unwrap_or(0)
        .max(0) as u32;

    let month_prefix = today.get(..7).unwrap_or(today);
    let like_pattern = format!("{month_prefix}%");
    let monthly_used: u32 = conn
        .query_row(
            "SELECT COALESCE(SUM(count), 0) FROM provider_usage
              WHERE provider_id = ?1 AND day LIKE ?2",
            params![provider_id, like_pattern],
            |row| row.get::<_, i64>(0),
        )
        .unwrap_or(0)
        .max(0) as u32;

    let daily_remaining = if policy.daily_quota == 0 {
        None
    } else {
        Some(policy.daily_quota.saturating_sub(daily_used))
    };
    let monthly_remaining = if policy.monthly_quota == 0 {
        None
    } else {
        Some(policy.monthly_quota.saturating_sub(monthly_used))
    };

    QuotaUsage {
        daily_used,
        monthly_used,
        daily_remaining,
        monthly_remaining,
    }
}

/// 返回日剩余与月剩余中的较小值；均不限制时返回 None
pub fn remaining_daily_monthly(conn: &Connection, provider_id: &str, today: &str) -> Option<u32> {
    let usage = usage_on_day(conn, provider_id, today);
    match (usage.daily_remaining, usage.monthly_remaining) {
        (Some(d), Some(m)) => Some(d.min(m)),
        (Some(d), None) => Some(d),
        (None, Some(m)) => Some(m),
        (None, None) => None,
    }
}

/// 计算当前任务中该源还能发起的剩余请求次数：取日剩余、月剩余、单任务剩余三者最小值；均不限则返回 None
pub fn remaining_for_task(
    conn: &Connection,
    provider_id: &str,
    today: &str,
    used_in_task: u32,
) -> Option<u32> {
    let policy = load_policy(conn, provider_id);
    let dm = remaining_daily_monthly(conn, provider_id, today);
    let per_task = if policy.per_task_limit == 0 {
        None
    } else {
        Some(policy.per_task_limit.saturating_sub(used_in_task))
    };
    match (dm, per_task) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

/// 原子累加记录指定供应商在当天的调用次数
pub fn record_usage(
    conn: &Connection,
    provider_id: &str,
    today: &str,
    delta: u32,
) -> rusqlite::Result<()> {
    if delta == 0 {
        return Ok(());
    }
    conn.execute(
        "INSERT INTO provider_usage (provider_id, day, count)
         VALUES (?1, ?2, ?3)
         ON CONFLICT(provider_id, day) DO UPDATE SET count = count + excluded.count",
        params![provider_id, today, delta as i64],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn memory_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(include_str!("../schema.sql")).unwrap();
        conn
    }

    #[test]
    fn default_policies_match_spec() {
        assert_eq!(
            default_policy("brightdata"),
            QuotaPolicy {
                monthly_quota: 5000,
                daily_quota: 160,
                per_task_limit: 3
            }
        );
        assert_eq!(
            default_policy("tavily"),
            QuotaPolicy {
                monthly_quota: 1000,
                daily_quota: 35,
                per_task_limit: 3
            }
        );
        assert_eq!(
            default_policy("exa"),
            QuotaPolicy {
                monthly_quota: 500,
                daily_quota: 20,
                per_task_limit: 3
            }
        );
        for free in ["zhihu_site", "zhihu_global", "rss", "arxiv", "google_news"] {
            assert_eq!(
                default_policy(free),
                QuotaPolicy {
                    monthly_quota: 0,
                    daily_quota: 0,
                    per_task_limit: 0
                }
            );
        }
    }

    #[test]
    fn tracks_daily_monthly_and_per_task_remaining() {
        let conn = memory_db();
        save_policy(&conn, "tavily", Some(10), Some(4), Some(3)).unwrap();
        record_usage(&conn, "tavily", "2026-11-01", 7).unwrap();
        record_usage(&conn, "tavily", "2026-11-27", 2).unwrap();
        record_usage(&conn, "tavily", "2026-10-31", 99).unwrap();

        let usage = usage_on_day(&conn, "tavily", "2026-11-27");
        assert_eq!(usage.daily_used, 2);
        assert_eq!(usage.monthly_used, 9, "只应汇总同月 2026-11 的用量");
        assert_eq!(usage.daily_remaining, Some(2));
        assert_eq!(usage.monthly_remaining, Some(1));

        // 日剩余 2、月剩余 1、单任务剩余 3 -> 取最小值 1
        assert_eq!(
            remaining_for_task(&conn, "tavily", "2026-11-27", 0),
            Some(1)
        );
        // 单任务已用 3 -> 剩余 0
        assert_eq!(
            remaining_for_task(&conn, "tavily", "2026-11-27", 3),
            Some(0)
        );

        // 0 表示不限制
        save_policy(&conn, "tavily", Some(0), Some(0), Some(0)).unwrap();
        assert_eq!(remaining_for_task(&conn, "tavily", "2026-11-27", 5), None);
    }
}
