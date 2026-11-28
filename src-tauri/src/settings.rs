// 本地设置读写：当前用于 LLM 服务配置，后续可扩展通知、时间窗等

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

pub const DEFAULT_BASE_URL: &str = "https://api.deepseek.com/v1";
pub const DEFAULT_MODEL: &str = "deepseek-chat";

pub const ANTI_BUBBLE_BALANCED: &str = "balanced";
pub const ANTI_BUBBLE_FOCUSED: &str = "focused";

/// 结构化全局个人画像（3.1A）：全系统唯一画像真相。
/// anti_bubble_mode = balanced 时画像只调阅读风格、过滤噪音红线并做专业匹配，
/// 不越权收窄跨领域日报任务的主题范围；focused 才允许更强地影响排序权重。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct UserProfile {
    #[serde(default)]
    pub identity: String,
    #[serde(default)]
    pub interests: Vec<String>,
    #[serde(default)]
    pub reading_style: String,
    #[serde(default)]
    pub redlines: Vec<String>,
    #[serde(default = "default_anti_bubble_mode")]
    pub anti_bubble_mode: String,
}

fn default_anti_bubble_mode() -> String {
    ANTI_BUBBLE_BALANCED.to_string()
}

impl Default for UserProfile {
    fn default() -> Self {
        Self {
            identity: String::new(),
            interests: Vec::new(),
            reading_style: String::new(),
            redlines: Vec::new(),
            anti_bubble_mode: default_anti_bubble_mode(),
        }
    }
}

impl UserProfile {
    pub fn is_focused(&self) -> bool {
        self.anti_bubble_mode == ANTI_BUBBLE_FOCUSED
    }

    /// 完整背景文本：竞赛预分级、对话助手等需要“精准认识用户”的场景使用。
    pub fn full_text(&self) -> String {
        profile_summary(self)
    }

    /// 精简过滤文本：规划/重排使用。balanced 只带阅读风格与噪音红线，
    /// 避免把全局身份与兴趣硬塞进跨领域任务、把任务主题掰偏。
    pub fn filter_text(&self) -> String {
        let mut lines: Vec<String> = Vec::new();
        if !self.reading_style.trim().is_empty() {
            lines.push(format!("阅读风格：{}", self.reading_style.trim()));
        }
        let redlines = join_non_empty(&self.redlines);
        if !redlines.is_empty() {
            lines.push(format!("噪音红线：{redlines}"));
        }
        lines.join("\n")
    }
}

fn normalize_anti_bubble_mode(mode: &str) -> String {
    if mode.trim().eq_ignore_ascii_case(ANTI_BUBBLE_FOCUSED) {
        ANTI_BUBBLE_FOCUSED.to_string()
    } else {
        ANTI_BUBBLE_BALANCED.to_string()
    }
}

fn anti_bubble_label(mode: &str) -> &'static str {
    if normalize_anti_bubble_mode(mode) == ANTI_BUBBLE_FOCUSED {
        "深度个性化（更强地按兴趣影响排序权重）"
    } else {
        "均衡防茧房（只调阅读风格与过滤红线，不越权收窄跨领域任务）"
    }
}

fn join_non_empty(items: &[String]) -> String {
    items
        .iter()
        .map(|item| item.trim())
        .filter(|item| !item.is_empty())
        .collect::<Vec<_>>()
        .join("、")
}

/// 生成简洁易读的画像汇总文本（写回旧 profile.hint，兼容所有旧调用方）
pub fn profile_summary(profile: &UserProfile) -> String {
    let mut lines: Vec<String> = Vec::new();
    if !profile.identity.trim().is_empty() {
        lines.push(format!("身份与专业背景：{}", profile.identity.trim()));
    }
    let interests = join_non_empty(&profile.interests);
    if !interests.is_empty() {
        lines.push(format!("核心关注方向：{interests}"));
    }
    if !profile.reading_style.trim().is_empty() {
        lines.push(format!("阅读风格：{}", profile.reading_style.trim()));
    }
    let redlines = join_non_empty(&profile.redlines);
    if !redlines.is_empty() {
        lines.push(format!("噪音红线：{redlines}"));
    }
    if lines.is_empty() {
        return String::new();
    }
    lines.push(format!(
        "防茧房模式：{}",
        anti_bubble_label(&profile.anti_bubble_mode)
    ));
    lines.join("\n")
}

/// 一次实际请求用的模型服务配置。
/// fallbacks 是按优先级排列的备用供应商：主供应商不可用时由 llm 层自动顺延。
#[derive(Clone)]
pub struct LlmConfig {
    pub base_url: String,
    pub model: String,
    pub api_key: String,
    pub fallbacks: Vec<LlmConfig>,
}

impl LlmConfig {
    /// 仅当前这一个供应商，不走 fallback（连接测试等场景使用）
    pub fn single(
        base_url: impl Into<String>,
        model: impl Into<String>,
        api_key: impl Into<String>,
    ) -> Self {
        Self {
            base_url: base_url.into(),
            model: model.into(),
            api_key: api_key.into(),
            fallbacks: Vec::new(),
        }
    }
}

pub const LLM_PROVIDERS_KEY: &str = "llm.providers";

/// 单个模型服务供应商（持久化结构，apiKey 只落在本地 settings 表）
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LlmProvider {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub api_key: String,
    #[serde(default)]
    pub supports_vision: bool,
}

/// 前端提交的供应商表单（apiKey 留空表示保持原密钥不变）
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LlmProviderInput {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub base_url: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub api_key: String,
    #[serde(default)]
    pub supports_vision: bool,
}

impl LlmProvider {
    pub fn is_usable(&self) -> bool {
        !self.api_key.trim().is_empty()
            && !self.base_url.trim().is_empty()
            && !self.model.trim().is_empty()
    }

    fn to_config(&self) -> LlmConfig {
        LlmConfig::single(
            self.base_url.clone(),
            self.model.clone(),
            self.api_key.clone(),
        )
    }

    fn normalize(mut self) -> Self {
        self.id = self.id.trim().to_string();
        self.name = self.name.trim().to_string();
        self.base_url = self.base_url.trim().trim_end_matches('/').to_string();
        self.model = self.model.trim().to_string();
        self.api_key = self.api_key.trim().to_string();
        if self.base_url.is_empty() {
            self.base_url = DEFAULT_BASE_URL.to_string();
        }
        if self.model.is_empty() {
            self.model = DEFAULT_MODEL.to_string();
        }
        if self.name.is_empty() {
            self.name = self.model.clone();
        }
        self
    }
}

/// 旧版单供应商配置（兼容迁移来源）
fn legacy_provider(conn: &Connection) -> LlmProvider {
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
    LlmProvider {
        id: "p1".to_string(),
        name: model.clone(),
        base_url,
        model,
        api_key,
        supports_vision: get(conn, "llm.supportsVision")
            .map(|value| value == "true" || value == "1")
            .unwrap_or(false),
    }
    .normalize()
}

/// 读取全部供应商（按优先级排序）。
/// 首次读取旧版本单配置时自动迁移成一条供应商并落盘。
pub fn load_llm_providers(conn: &Connection) -> Vec<LlmProvider> {
    if let Some(raw) = get(conn, LLM_PROVIDERS_KEY) {
        if let Ok(list) = serde_json::from_str::<Vec<LlmProvider>>(&raw) {
            // 用户删空后保持为空，不能回落到旧配置复活已删除的供应商
            return list
                .into_iter()
                .filter(|p| !p.id.is_empty() || !p.base_url.is_empty() || !p.model.is_empty())
                .map(LlmProvider::normalize)
                .collect();
        }
    }
    let migrated = vec![legacy_provider(conn)];
    let _ = save_llm_providers(conn, &migrated);
    migrated
}

pub fn save_llm_providers(conn: &Connection, providers: &[LlmProvider]) -> rusqlite::Result<()> {
    let json = serde_json::to_string(providers).unwrap_or_else(|_| "[]".to_string());
    set(conn, LLM_PROVIDERS_KEY, &json)
}

/// 把前端表单合并进现有供应商：空 apiKey 沿用同 id 的旧密钥，空 id 自动生成。
/// 返回按提交顺序排列的新列表（顺序即优先级）。
pub fn merge_provider_inputs(
    existing: &[LlmProvider],
    inputs: Vec<LlmProviderInput>,
) -> Result<Vec<LlmProvider>, String> {
    let stamp = chrono::Local::now().timestamp_millis();
    let mut merged: Vec<LlmProvider> = Vec::new();
    for (index, input) in inputs.into_iter().enumerate() {
        let name = input.name.trim().to_string();
        let base_url = input.base_url.trim().trim_end_matches('/').to_string();
        let model = input.model.trim().to_string();
        let input_key = input.api_key.trim().to_string();
        let blank = name.is_empty()
            && base_url.is_empty()
            && model.is_empty()
            && input_key.is_empty()
            && !input.supports_vision;
        if blank {
            continue;
        }
        let position = merged.len() + 1;
        if base_url.is_empty() {
            return Err(format!("第 {position} 个供应商的接口地址不能为空"));
        }
        if model.is_empty() {
            return Err(format!("第 {position} 个供应商的模型名称不能为空"));
        }
        let mut id = input.id.trim().to_string();
        if id.is_empty() {
            id = format!("p{stamp}{index}");
        }
        let api_key = if input_key.is_empty() {
            existing
                .iter()
                .find(|p| p.id == id)
                .map(|p| p.api_key.clone())
                .unwrap_or_default()
        } else {
            input_key
        };
        if api_key.is_empty() {
            return Err(format!(
                "「{}」缺少 API Key",
                if name.is_empty() {
                    model.clone()
                } else {
                    name.clone()
                }
            ));
        }
        merged.push(
            LlmProvider {
                id,
                name,
                base_url,
                model,
                api_key,
                supports_vision: input.supports_vision,
            }
            .normalize(),
        );
    }
    Ok(merged)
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

/// 读取实际生效的 LLM 配置：按供应商优先级取第一条可用项作为主配置，
/// 其余可用项进入 fallbacks，由 llm 层在失败时自动顺延。
pub fn load_llm(conn: &Connection) -> LlmConfig {
    let providers = load_llm_providers(conn);
    let mut ordered: Vec<&LlmProvider> = providers.iter().filter(|p| p.is_usable()).collect();
    if ordered.is_empty() {
        // 一个可用供应商都没有：仍返回首条配置或默认值，让调用方给出明确报错
        if let Some(first) = providers.first() {
            return first.to_config();
        }
        let api_key = crate::config::secret("LLM_API_KEY")
            .or_else(|| crate::config::secret("DEEPSEEK_API_KEY"))
            .unwrap_or_default();
        return LlmConfig::single(DEFAULT_BASE_URL, DEFAULT_MODEL, api_key);
    }
    let primary = ordered.remove(0).to_config();
    LlmConfig {
        fallbacks: ordered.into_iter().map(|p| p.to_config()).collect(),
        ..primary
    }
}

/// 只要有任一供应商支持图片识别，就允许前端上传图片（实际调用会走 fallback 链）
pub fn llm_supports_vision(conn: &Connection) -> bool {
    load_llm_providers(conn)
        .iter()
        .any(|p| p.supports_vision && p.is_usable())
}

/// 用户个人背景提示（供追踪清单预分级与后续画像使用）
pub fn profile_hint(conn: &Connection) -> String {
    get(conn, "profile.hint").unwrap_or_default()
}

/// 读取结构化个人画像。
/// 兼容迁移：profile.structured 为空但旧 profile.hint 非空时，自动把旧文本迁入 identity。
pub fn get_user_profile(conn: &Connection) -> UserProfile {
    if let Some(raw) = get(conn, "profile.structured").filter(|value| !value.trim().is_empty()) {
        if let Ok(mut profile) = serde_json::from_str::<UserProfile>(&raw) {
            profile.anti_bubble_mode = normalize_anti_bubble_mode(&profile.anti_bubble_mode);
            return profile;
        }
    }

    let hint = profile_hint(conn);
    if hint.trim().is_empty() {
        return UserProfile::default();
    }
    let profile = UserProfile {
        identity: hint.trim().to_string(),
        ..Default::default()
    };
    // 首次读取即落盘，后续以结构化数据为准；这里只写 structured，保留原始 hint 文本
    if let Ok(json) = serde_json::to_string(&profile) {
        let _ = set(conn, "profile.structured", &json);
    }
    profile
}

/// 保存结构化画像：写 profile.structured，并生成汇总文本同步写回 profile.hint。
/// 双向同步保证竞赛预分级、Copilot 对话等旧调用方零破坏衔接。
pub fn save_user_profile(conn: &Connection, profile: &UserProfile) -> rusqlite::Result<()> {
    let mut profile = profile.clone();
    profile.anti_bubble_mode = normalize_anti_bubble_mode(&profile.anti_bubble_mode);
    profile.identity = profile.identity.trim().to_string();
    profile.reading_style = profile.reading_style.trim().to_string();
    profile.interests = profile
        .interests
        .into_iter()
        .map(|item| item.trim().to_string())
        .filter(|item| !item.is_empty())
        .collect();
    profile.redlines = profile
        .redlines
        .into_iter()
        .map(|item| item.trim().to_string())
        .filter(|item| !item.is_empty())
        .collect();

    let json = serde_json::to_string(&profile).unwrap_or_else(|_| "{}".to_string());
    set(conn, "profile.structured", &json)?;
    set(conn, "profile.hint", &profile_summary(&profile))?;
    Ok(())
}

/// 用一段文本更新画像。
/// 传入的是结构化汇总文本（含“身份与专业背景：/核心关注方向：/阅读风格：/噪音红线：”行前缀）时，
/// 按行拆解回填到对应字段，展示用的“防茧房模式：”行忽略、保留原模式；
/// 只有不含任何结构化前缀的纯文本（如竞赛上传时填的背景说明）才只更新 identity。
/// 这样对话确认后的 full_text 回写不会把整段文本塞进 identity 造成重复嵌套滚雪球。
pub fn save_profile_text(conn: &Connection, text: &str) -> rusqlite::Result<()> {
    let mut profile = get_user_profile(conn);
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return save_user_profile(conn, &profile);
    }

    let mut structured = false;
    let mut identity: Option<String> = None;
    let mut interests: Option<Vec<String>> = None;
    let mut reading_style: Option<String> = None;
    let mut redlines: Option<Vec<String>> = None;
    for line in trimmed.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("身份与专业背景：") {
            identity = Some(rest.trim().to_string());
            structured = true;
        } else if let Some(rest) = line.strip_prefix("核心关注方向：") {
            interests = Some(split_profile_list(rest));
            structured = true;
        } else if let Some(rest) = line.strip_prefix("阅读风格：") {
            reading_style = Some(rest.trim().to_string());
            structured = true;
        } else if let Some(rest) = line.strip_prefix("噪音红线：") {
            redlines = Some(split_profile_list(rest));
            structured = true;
        } else if line.starts_with("防茧房模式：") {
            // 展示用行，忽略并保留原有模式
            structured = true;
        }
    }

    if structured {
        if let Some(value) = identity {
            profile.identity = value;
        }
        if let Some(value) = interests {
            profile.interests = value;
        }
        if let Some(value) = reading_style {
            profile.reading_style = value;
        }
        if let Some(value) = redlines {
            profile.redlines = value;
        }
    } else {
        profile.identity = trimmed.to_string();
    }
    save_user_profile(conn, &profile)
}

/// 把“核心关注方向/噪音红线”一行拆成数组，兼容顿号与中英文逗号
fn split_profile_list(text: &str) -> Vec<String> {
    text.split(|c: char| c == '、' || c == ',' || c == '，')
        .map(|item| item.trim().to_string())
        .filter(|item| !item.is_empty())
        .collect()
}

/// 简报探索位开关：默认开启
pub fn brief_exploration_enabled(conn: &Connection) -> bool {
    get(conn, "brief.explorationEnabled")
        .map(|value| value == "true" || value == "1")
        .unwrap_or(true)
}

/// 开机自启动开关：默认开启
pub fn auto_start_enabled(conn: &Connection) -> bool {
    get(conn, "app.autoStart")
        .map(|value| value == "true" || value == "1")
        .unwrap_or(true)
}

pub fn save_auto_start_enabled(conn: &Connection, enabled: bool) -> rusqlite::Result<()> {
    set(conn, "app.autoStart", if enabled { "true" } else { "false" })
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
    set(
        conn,
        "scheduler.quietEnabled",
        if enabled { "true" } else { "false" },
    )?;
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

    fn memory_db() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(include_str!("schema.sql")).unwrap();
        conn
    }

    #[test]
    fn user_profile_roundtrip_and_default_mode() {
        let conn = memory_db();
        let profile = UserProfile {
            identity: "大三计算机专业学生".to_string(),
            interests: vec!["大模型".to_string(), "系统安全".to_string()],
            reading_style: "偏重技术原理与基准数据".to_string(),
            redlines: vec!["培训机构软广".to_string(), "标题党".to_string()],
            anti_bubble_mode: String::new(),
        };
        save_user_profile(&conn, &profile).unwrap();

        let loaded = get_user_profile(&conn);
        assert_eq!(loaded.identity, "大三计算机专业学生");
        assert_eq!(
            loaded.interests,
            vec!["大模型".to_string(), "系统安全".to_string()]
        );
        assert_eq!(loaded.anti_bubble_mode, ANTI_BUBBLE_BALANCED);
        // 双向同步：hint 汇总文本必须能看到关键信息
        let hint = profile_hint(&conn);
        assert!(hint.contains("大三计算机专业学生"));
        assert!(hint.contains("培训机构软广"));
    }

    #[test]
    fn legacy_profile_hint_migrates_into_identity() {
        let conn = memory_db();
        set(&conn, "profile.hint", "大四 信息安全专业 准备考研").unwrap();

        let profile = get_user_profile(&conn);
        assert_eq!(profile.identity, "大四 信息安全专业 准备考研");
        assert_eq!(profile.anti_bubble_mode, ANTI_BUBBLE_BALANCED);
        // 迁移后应已落盘为结构化数据，后续以 structured 为准
        assert!(get(&conn, "profile.structured").is_some());
    }

    #[test]
    fn save_profile_text_keeps_structured_and_hint_in_sync() {
        let conn = memory_db();
        let profile = UserProfile {
            identity: "旧身份".to_string(),
            reading_style: "要一手来源和基准数据".to_string(),
            redlines: vec!["搬运水文".to_string()],
            ..Default::default()
        };
        save_user_profile(&conn, &profile).unwrap();

        save_profile_text(&conn, "新身份：大三计算机专业学生").unwrap();
        let loaded = get_user_profile(&conn);
        assert_eq!(loaded.identity, "新身份：大三计算机专业学生");
        assert_eq!(
            loaded.reading_style, "要一手来源和基准数据",
            "更新身份不应丢失其它字段"
        );
        let hint = profile_hint(&conn);
        assert!(hint.contains("新身份：大三计算机专业学生"));
        assert!(hint.contains("要一手来源和基准数据"));
    }

    #[test]
    fn save_profile_text_reparses_full_text_without_nesting() {
        let conn = memory_db();
        let profile = UserProfile {
            identity: "大三计算机专业学生".to_string(),
            interests: vec!["大模型".to_string(), "系统安全".to_string()],
            reading_style: "偏重技术原理与基准数据".to_string(),
            redlines: vec!["培训机构软广".to_string(), "标题党".to_string()],
            anti_bubble_mode: ANTI_BUBBLE_FOCUSED.to_string(),
        };
        save_user_profile(&conn, &profile).unwrap();

        // 模拟对话确认：模型基于 full_text 改了几个字后回写
        let edited = profile
            .full_text()
            .replace("大三计算机专业学生", "大四计算机专业学生，主攻系统安全")
            .replace("大模型、系统安全", "大模型,系统安全,隐私计算")
            .replace("偏重技术原理与基准数据", "偏重技术原理、基准数据与一手来源")
            .replace("培训机构软广、标题党", "培训机构软广，标题党，搬运水文");
        save_profile_text(&conn, &edited).unwrap();

        let loaded = get_user_profile(&conn);
        assert_eq!(loaded.identity, "大四计算机专业学生，主攻系统安全");
        assert_eq!(
            loaded.interests,
            vec![
                "大模型".to_string(),
                "系统安全".to_string(),
                "隐私计算".to_string()
            ]
        );
        assert_eq!(loaded.reading_style, "偏重技术原理、基准数据与一手来源");
        assert_eq!(
            loaded.redlines,
            vec![
                "培训机构软广".to_string(),
                "标题党".to_string(),
                "搬运水文".to_string()
            ]
        );
        assert_eq!(
            loaded.anti_bubble_mode, ANTI_BUBBLE_FOCUSED,
            "展示用模式行应保留原模式"
        );

        // 绝不能出现重复嵌套：身份行只能出现一次
        let hint = profile_hint(&conn);
        assert_eq!(
            hint.matches("身份与专业背景：").count(),
            1,
            "出现重复嵌套: {hint}"
        );
        assert!(
            !hint.contains("身份与专业背景：身份与专业背景"),
            "身份前缀被二次写入: {hint}"
        );

        // 再回写一次也不应滚雪球
        save_profile_text(&conn, &get_user_profile(&conn).full_text()).unwrap();
        assert_eq!(profile_hint(&conn), hint, "二次回写后 hint 应保持稳定");
    }

    #[test]
    fn save_profile_text_without_prefix_only_updates_identity() {
        let conn = memory_db();
        let profile = UserProfile {
            identity: "旧身份".to_string(),
            reading_style: "要一手来源".to_string(),
            redlines: vec!["搬运水文".to_string()],
            ..Default::default()
        };
        save_user_profile(&conn, &profile).unwrap();

        save_profile_text(&conn, "计科大三，做过两个 RAG 项目").unwrap();
        let loaded = get_user_profile(&conn);
        assert_eq!(loaded.identity, "计科大三，做过两个 RAG 项目");
        assert_eq!(loaded.reading_style, "要一手来源", "纯文本不应清空其它字段");
        assert_eq!(loaded.redlines, vec!["搬运水文".to_string()]);
    }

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

    #[test]
    fn legacy_single_config_migrates_to_provider_list() {
        let conn = memory_db();
        set(&conn, "llm.baseUrl", "https://api.deepseek.com/v1").unwrap();
        set(&conn, "llm.model", "deepseek-chat").unwrap();
        set(&conn, "llm.apiKey", "sk-legacy").unwrap();
        set(&conn, "llm.supportsVision", "true").unwrap();

        let providers = load_llm_providers(&conn);
        assert_eq!(providers.len(), 1);
        assert_eq!(providers[0].api_key, "sk-legacy");
        assert!(providers[0].supports_vision);
        // 迁移结果应已落盘，后续不再依赖旧键
        assert!(get(&conn, LLM_PROVIDERS_KEY).is_some());

        let cfg = load_llm(&conn);
        assert_eq!(cfg.model, "deepseek-chat");
        assert!(cfg.fallbacks.is_empty());
    }

    #[test]
    fn load_llm_builds_priority_fallback_chain() {
        let conn = memory_db();
        let providers = vec![
            LlmProvider {
                id: "p1".to_string(),
                name: "主".to_string(),
                base_url: "https://a.example/v1".to_string(),
                model: "model-a".to_string(),
                api_key: "sk-a".to_string(),
                supports_vision: false,
            },
            LlmProvider {
                id: "p2".to_string(),
                name: "备".to_string(),
                base_url: "https://b.example/v1".to_string(),
                model: "model-b".to_string(),
                api_key: "sk-b".to_string(),
                supports_vision: true,
            },
            // 没填密钥的供应商不参与请求链
            LlmProvider {
                id: "p3".to_string(),
                name: "未配置".to_string(),
                base_url: "https://c.example/v1".to_string(),
                model: "model-c".to_string(),
                api_key: String::new(),
                supports_vision: false,
            },
        ];
        save_llm_providers(&conn, &providers).unwrap();

        let cfg = load_llm(&conn);
        assert_eq!(cfg.model, "model-a");
        assert_eq!(cfg.fallbacks.len(), 1);
        assert_eq!(cfg.fallbacks[0].model, "model-b");
        assert!(llm_supports_vision(&conn));
    }

    #[test]
    fn merge_provider_inputs_keeps_existing_key_and_submitted_order() {
        let existing = vec![LlmProvider {
            id: "p1".to_string(),
            name: "旧名".to_string(),
            base_url: "https://a.example/v1".to_string(),
            model: "model-a".to_string(),
            api_key: "sk-old".to_string(),
            supports_vision: false,
        }];
        let merged = merge_provider_inputs(
            &existing,
            vec![
                LlmProviderInput {
                    id: "p2".to_string(),
                    name: "新的主".to_string(),
                    base_url: "https://b.example/v1".to_string(),
                    model: "model-b".to_string(),
                    api_key: "sk-b".to_string(),
                    supports_vision: false,
                },
                LlmProviderInput {
                    id: "p1".to_string(),
                    name: "改名".to_string(),
                    base_url: "https://a.example/v1".to_string(),
                    model: "model-a".to_string(),
                    api_key: String::new(),
                    supports_vision: true,
                },
            ],
        )
        .unwrap();
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].id, "p2", "提交顺序即优先级");
        assert_eq!(merged[1].api_key, "sk-old", "留空密钥应沿用旧值");
        assert!(merged[1].supports_vision);
    }

    #[test]
    fn merge_provider_inputs_skips_blank_card_and_rejects_missing_key() {
        let merged = merge_provider_inputs(&[], vec![LlmProviderInput::default()]).unwrap();
        assert!(merged.is_empty(), "空白卡片不应落盘");

        let err = merge_provider_inputs(
            &[],
            vec![LlmProviderInput {
                name: "无密钥".to_string(),
                base_url: "https://a.example/v1".to_string(),
                model: "model-a".to_string(),
                ..Default::default()
            }],
        )
        .unwrap_err();
        assert!(err.contains("缺少 API Key"), "{err}");
    }
}
