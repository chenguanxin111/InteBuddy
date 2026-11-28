// 节点事件追踪（1.3B）：通用事件状态流转纯函数。
// 只依赖 chrono 做日期计算，不碰网络、DB、AppHandle，便于单元测试。

use chrono::{Datelike, Duration, NaiveDate};

pub const DATE_FMT: &str = "%Y-%m-%d";

/// 将历史 P0/P1/P2 或自然语言优先级归一为二元模型：`focus`（重点关注）/ `normal`（普通追踪）。
pub fn normalize_priority(raw: &str) -> &'static str {
    let trimmed = raw.trim();
    if trimmed.eq_ignore_ascii_case("focus")
        || trimmed.eq_ignore_ascii_case("p0")
        || trimmed.eq_ignore_ascii_case("starred")
        || trimmed.eq_ignore_ascii_case("high")
        || trimmed == "重点"
        || trimmed == "重点关注"
    {
        "focus"
    } else {
        "normal"
    }
}

/// 是否属于「重点关注」条目
pub fn is_focus(priority: &str) -> bool {
    normalize_priority(priority) == "focus"
}

/// 状态机所需的全部时间信息。由调用方从条目与核验结果中组装。
#[derive(Debug, Clone)]
pub struct TimeInfo {
    /// 每年大致月份 1-12
    pub estimated_month: Option<i32>,
    /// 当前有效周期的精确截止日（往年旧日期不得传入）
    pub exact_deadline: Option<String>,
    /// 旧截止月，用于在缺 estimated_month 时推断明年窗口
    pub old_deadline_month: Option<i32>,
    /// 本周期是否明确取消/停办（"通知尚未发布"必须为 false）
    pub cancelled_this_year: bool,
    /// 本轮是否刚完成摸底且仍无线索
    pub just_probed: bool,
    /// 是否按年循环（true=周期性事件，过期后自动滚动下一年；false=一次性节点，过期即归档）
    pub recurring: bool,
}

impl Default for TimeInfo {
    fn default() -> Self {
        Self {
            estimated_month: None,
            exact_deadline: None,
            old_deadline_month: None,
            cancelled_this_year: false,
            just_probed: false,
            recurring: true,
        }
    }
}

pub fn parse_date(value: Option<&str>) -> Option<NaiveDate> {
    value.and_then(|raw| {
        let raw = raw.trim();
        let day = if raw.len() >= 10 { &raw[..10] } else { raw };
        NaiveDate::parse_from_str(day, DATE_FMT).ok()
    })
}

/// 统一日期格式：补 00:00:00，使字典序等于时间序，可直接字符串比较到期。
pub fn fmt_date(date: NaiveDate) -> String {
    format!("{} 00:00:00", date.format(DATE_FMT))
}

fn month_of(value: Option<i32>) -> Option<i32> {
    value.filter(|m| (1..=12).contains(m))
}

/// 下个目标月 1 号；当前就在目标月内时返回今天（视为 0 天）。
fn window_start(today: NaiveDate, month: i32) -> NaiveDate {
    if today.month() == month as u32 {
        return today;
    }
    let year = today.year();
    NaiveDate::from_ymd_opt(year, month as u32, 1)
        .filter(|start| *start > today)
        .or_else(|| NaiveDate::from_ymd_opt(year + 1, month as u32, 1))
        .unwrap_or_else(|| today + Duration::days(365))
}

/// 下一个目标月：今年该月 1 号若已过（含当月），则取明年该月。
fn next_occurrence_month_start(today: NaiveDate, month: i32) -> NaiveDate {
    match NaiveDate::from_ymd_opt(today.year(), month as u32, 1) {
        Some(start) if start > today => start,
        _ => NaiveDate::from_ymd_opt(today.year() + 1, month as u32, 1)
            .unwrap_or_else(|| today + Duration::days(365)),
    }
}

/// 下一届预计月前 45 天开始再次关注；若算出的时间已过，则至少留到明天。
fn resume_before_next_year(today: NaiveDate, month: Option<i32>) -> String {
    match month_of(month) {
        Some(m) => {
            let target = next_occurrence_month_start(today, m) - Duration::days(45);
            fmt_date(if target <= today {
                today + Duration::days(1)
            } else {
                target
            })
        }
        None => fmt_date(today + Duration::days(30)),
    }
}

/// 核心状态流转。所有条目（重点关注/普通追踪）均持续追踪，仅检查节拍不同。返回 (新状态, 下次核验时间)。
pub fn next_state(
    today: NaiveDate,
    priority: &str,
    state: &str,
    info: &TimeInfo,
) -> (String, Option<String>) {
    // 只有证据明确写明本周期取消/停办才走这里；"通知尚未发布"不得进入 EXPIRED
    if info.cancelled_this_year {
        if info.recurring {
            let month =
                month_of(info.estimated_month).or_else(|| month_of(info.old_deadline_month));
            return (
                "EXPIRED".to_string(),
                Some(resume_before_next_year(today, month)),
            );
        }
        return ("EXPIRED".to_string(), None);
    }

    // 尚未锁定当前周期的状态：往年旧截止日只作月份线索，绝不据此判 EXPIRED
    let deadline = parse_date(info.exact_deadline.as_deref())
        .filter(|d| !(matches!(state, "UNLOCATED" | "DORMANT" | "APPROACHING") && *d < today));

    if let Some(deadline) = deadline {
        if today > deadline {
            if info.recurring {
                let month = month_of(info.estimated_month)
                    .or_else(|| month_of(info.old_deadline_month))
                    .or_else(|| Some(deadline.month() as i32));
                return (
                    "EXPIRED".to_string(),
                    Some(resume_before_next_year(today, month)),
                );
            }
            return ("EXPIRED".to_string(), None);
        }
        let days = (deadline - today).num_days();
        if days <= 7 {
            // 含当天，每天核验一次防临时延期
            return (
                "URGENT".to_string(),
                Some(fmt_date(today + Duration::days(1))),
            );
        }
        // 进入 7 天冲刺期的当天必须立刻联网核查一次
        let sprint = deadline - Duration::days(7);
        let check = (today + Duration::days(7)).min(sprint);
        return ("CONFIRMED".to_string(), Some(fmt_date(check)));
    }

    // 月份线索：优先预计月份，其次从往年旧截止日推出的月份，进入休眠等窗口
    if let Some(month) =
        month_of(info.estimated_month).or_else(|| month_of(info.old_deadline_month))
    {
        let start = window_start(today, month);
        let days = (start - today).num_days().max(0);
        if days > 35 {
            // 睡不过头：最晚 30 天后醒，且窗口前 35 天必醒
            let wake = (today + Duration::days(30)).min(start - Duration::days(35));
            return (
                "DORMANT".to_string(),
                Some(fmt_date(wake.max(today + Duration::days(1)))),
            );
        }
        let step = if is_focus(priority) { 3 } else { 6 };
        return (
            "APPROACHING".to_string(),
            Some(fmt_date(today + Duration::days(step))),
        );
    }

    // 无截止日、无月份：刚导入立即入队；摸底后仍无线索才按关注度推后复查
    if info.just_probed {
        let days = if is_focus(priority) { 7 } else { 14 };
        (
            "UNLOCATED".to_string(),
            Some(fmt_date(today + Duration::days(days))),
        )
    } else {
        ("UNLOCATED".to_string(), None)
    }
}

/// 滚动至下一周期：清空精确日期，保留/补齐月份，按新周期重算状态。
pub fn rollover_state(
    today: NaiveDate,
    priority: &str,
    month_hint: Option<i32>,
) -> (String, Option<String>) {
    next_state(
        today,
        priority,
        "UNLOCATED",
        &TimeInfo {
            estimated_month: month_of(month_hint),
            ..Default::default()
        },
    )
}

/// 提醒阶梯序号：0→0，7→1，3→2，1→3。禁止直接比较数字大小。
pub fn stage_rank(stage: i32) -> i32 {
    match stage {
        7 => 1,
        3 => 2,
        1 => 3,
        _ => 0,
    }
}

/// 当前应处阶梯（仅针对有精确截止日的 P0/P1）。
pub fn current_stage(today: NaiveDate, deadline: NaiveDate) -> i32 {
    let days = (deadline - today).num_days();
    if days <= 1 {
        1
    } else if days <= 3 {
        3
    } else if days <= 7 {
        7
    } else {
        0
    }
}

/// 只有严格升级才发通知；同阶梯与时间倒流都不重复发。
pub fn should_remind(current: i32, reminded: i32) -> bool {
    stage_rank(current) > stage_rank(reminded)
}

/// 官方延期导致新截止日回到 7 天之外时，重置提醒阶梯。
pub fn stage_after_new_deadline(
    today: NaiveDate,
    new_deadline: Option<NaiveDate>,
    old_stage: i32,
) -> i32 {
    match new_deadline {
        Some(deadline) if (deadline - today).num_days() > 7 => 0,
        _ => old_stage,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> NaiveDate {
        NaiveDate::parse_from_str(s, DATE_FMT).unwrap()
    }

    #[test]
    fn p2_still_scheduled() {
        let (state, next) = next_state(
            d("2026-11-24"),
            "P2",
            "URGENT",
            &TimeInfo {
                exact_deadline: Some("2026-11-25".into()),
                ..Default::default()
            },
        );
        assert_eq!(state, "URGENT");
        assert_eq!(next.as_deref(), Some("2026-11-25 00:00:00"));
    }

    #[test]
    fn explicit_cancel_resumes_next_year_before_window() {
        let (state, next) = next_state(
            d("2026-11-24"),
            "P0",
            "URGENT",
            &TimeInfo {
                estimated_month: Some(3),
                cancelled_this_year: true,
                ..Default::default()
            },
        );
        assert_eq!(state, "EXPIRED");
        // 明年 3 月 1 日前 45 天 = 2027-01-15
        assert_eq!(next.as_deref(), Some("2027-01-15 00:00:00"));
    }

    #[test]
    fn unpublished_notice_keeps_dormant_or_unlocated() {
        // 预计月份（10 月）今年已过：绝不判 EXPIRED，保持 DORMANT 等明年窗口
        let (state, next) = next_state(
            d("2026-11-24"),
            "P1",
            "DORMANT",
            &TimeInfo {
                estimated_month: Some(10),
                ..Default::default()
            },
        );
        assert_eq!(state, "DORMANT");
        assert_eq!(next.as_deref(), Some("2026-12-24 00:00:00"));

        // 预计月份就在当前窗口：按关注度节拍蹲守（普通 6 天，重点 3 天）
        let (state, next) = next_state(
            d("2026-11-24"),
            "normal",
            "DORMANT",
            &TimeInfo {
                estimated_month: Some(11),
                ..Default::default()
            },
        );
        assert_eq!(state, "APPROACHING");
        assert_eq!(next.as_deref(), Some("2026-11-30 00:00:00"));

        let (state, next) = next_state(
            d("2026-11-24"),
            "P1",
            "UNLOCATED",
            &TimeInfo {
                just_probed: true,
                ..Default::default()
            },
        );
        assert_eq!(state, "UNLOCATED");
        assert_eq!(next.as_deref(), Some("2026-12-08 00:00:00"));
    }

    #[test]
    fn unlocated_ignores_past_deadline() {
        // 刚导入的 UNLOCATED 若带了往年旧截止日，只能推后复查，绝不 EXPIRED
        let (state, next) = next_state(
            d("2026-11-24"),
            "P0",
            "UNLOCATED",
            &TimeInfo {
                exact_deadline: Some("2025-03-15".into()),
                old_deadline_month: Some(3),
                just_probed: true,
                ..Default::default()
            },
        );
        assert_eq!(state, "DORMANT");
        assert!(next.is_some());
    }

    #[test]
    fn unlocated_fresh_import_is_immediately_due() {
        let (state, next) = next_state(d("2026-11-24"), "P1", "UNLOCATED", &TimeInfo::default());
        assert_eq!(state, "UNLOCATED");
        assert_eq!(next, None);
    }

    #[test]
    fn confirmed_checks_at_sprint_boundary() {
        // 距截止 20 天：today+7 与 deadline-7 取更早者
        let (state, next) = next_state(
            d("2026-11-24"),
            "P0",
            "CONFIRMED",
            &TimeInfo {
                exact_deadline: Some("2026-12-14".into()),
                ..Default::default()
            },
        );
        assert_eq!(state, "CONFIRMED");
        // 取「今天 + 7 天」与「截止日前 7 天」较早者 = 2026-12-01
        assert_eq!(next.as_deref(), Some("2026-12-01 00:00:00"));

        // 距截止 8 天：明天即进入 7 天窗口
        let (_, next) = next_state(
            d("2026-11-24"),
            "P0",
            "CONFIRMED",
            &TimeInfo {
                exact_deadline: Some("2026-12-02".into()),
                ..Default::default()
            },
        );
        assert_eq!(next.as_deref(), Some("2026-11-25 00:00:00"));
    }

    #[test]
    fn urgent_daily_and_expired_resume() {
        let (state, next) = next_state(
            d("2026-11-24"),
            "P0",
            "CONFIRMED",
            &TimeInfo {
                exact_deadline: Some("2026-11-30".into()),
                ..Default::default()
            },
        );
        assert_eq!(state, "URGENT");
        assert_eq!(next.as_deref(), Some("2026-11-25 00:00:00"));

        let (state, next) = next_state(
            d("2026-11-24"),
            "P1",
            "URGENT",
            &TimeInfo {
                exact_deadline: Some("2026-11-20".into()),
                estimated_month: Some(11),
                ..Default::default()
            },
        );
        assert_eq!(state, "EXPIRED");
        assert!(next.is_some());
    }

    #[test]
    fn dormant_wakes_before_window() {
        let (state, next) = next_state(
            d("2026-01-01"),
            "P1",
            "DORMANT",
            &TimeInfo {
                estimated_month: Some(3),
                ..Default::default()
            },
        );
        assert_eq!(state, "DORMANT");
        // min(1/31, 3/1 前 35 天 = 1/25)
        assert_eq!(next.as_deref(), Some("2026-01-25 00:00:00"));
    }

    #[test]
    fn cross_year_window_and_rollover() {
        // 12 月，目标月 1 月：视为距下个 1 月 1 号 8 天 → APPROACHING
        let (state, _) = next_state(
            d("2026-12-24"),
            "P0",
            "DORMANT",
            &TimeInfo {
                estimated_month: Some(1),
                ..Default::default()
            },
        );
        assert_eq!(state, "APPROACHING");

        let (state, next) = rollover_state(d("2026-11-24"), "P0", Some(3));
        assert_eq!(state, "DORMANT");
        assert!(next.is_some());
        let (state, next) = rollover_state(d("2026-11-24"), "P1", None);
        assert_eq!(state, "UNLOCATED");
        assert_eq!(next, None);
    }

    #[test]
    fn reminder_stage_ladder() {
        assert_eq!(stage_rank(0), 0);
        assert_eq!(stage_rank(7), 1);
        assert_eq!(stage_rank(3), 2);
        assert_eq!(stage_rank(1), 3);
        assert!(should_remind(7, 0));
        assert!(should_remind(3, 7));
        assert!(!should_remind(7, 7));
        assert!(!should_remind(3, 1)); // 时间倒流不回退
        assert_eq!(current_stage(d("2026-11-24"), d("2026-11-27")), 3);
        assert_eq!(current_stage(d("2026-11-24"), d("2026-12-20")), 0);
    }

    #[test]
    fn delay_resets_reminder() {
        let today = d("2026-11-24");
        assert_eq!(stage_after_new_deadline(today, Some(d("2026-12-20")), 7), 0);
        assert_eq!(stage_after_new_deadline(today, Some(d("2026-11-27")), 7), 7);
    }
}
