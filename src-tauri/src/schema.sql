-- InteBuddy 初始数据库结构（M0）
-- 说明：字段与《初版方案》7.5 保持一致，后续阶段按需增量迁移。

PRAGMA foreign_keys = ON;

CREATE TABLE IF NOT EXISTS topics (
  id          INTEGER PRIMARY KEY AUTOINCREMENT,
  name        TEXT NOT NULL UNIQUE,
  created_at  TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS tasks (
  id                INTEGER PRIMARY KEY AUTOINCREMENT,
  name              TEXT NOT NULL,
  status            TEXT NOT NULL DEFAULT 'active',   -- active / paused
  freq_type         TEXT NOT NULL DEFAULT 'daily',    -- manual / daily / weekly
  freq_time         TEXT NOT NULL DEFAULT '08:30',
  freq_days         TEXT,                             -- JSON 数组：每周执行的星期（1=周一 … 7=周日）
  time_window_days  INTEGER NOT NULL DEFAULT 7,
  max_per_source    INTEGER NOT NULL DEFAULT 20,
  sources           TEXT,
  goal              TEXT NOT NULL DEFAULT '',          -- 自然语言监控目标：核心关注信号与排除边界
  angles            TEXT,                              -- JSON 数组：2-4 个互补关注维度/子方向
  last_run_at       TEXT,
  next_run_at       TEXT,
  created_at        TEXT NOT NULL DEFAULT (datetime('now')),
  updated_at        TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS task_terms (
  id        INTEGER PRIMARY KEY AUTOINCREMENT,
  task_id   INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  kind      TEXT NOT NULL,                             -- keyword / block
  value     TEXT NOT NULL,
  weight    REAL NOT NULL DEFAULT 1.0,
  origin    TEXT NOT NULL DEFAULT 'user'               -- user / llm / preference
);

CREATE TABLE IF NOT EXISTS task_topics (
  task_id   INTEGER NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  topic_id  INTEGER NOT NULL REFERENCES topics(id) ON DELETE CASCADE,
  is_primary INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (task_id, topic_id)
);

CREATE TABLE IF NOT EXISTS items (
  id            INTEGER PRIMARY KEY AUTOINCREMENT,
  source        TEXT NOT NULL,                         -- arxiv / rss / zhihu_site / zhihu_global / tavily / exa
  external_id   TEXT,
  title         TEXT NOT NULL,
  url           TEXT NOT NULL,
  url_norm      TEXT NOT NULL,
  title_fp      TEXT,
  author        TEXT,
  published_at  TEXT,
  snippet       TEXT,
  fetched_at    TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_items_url_norm ON items(url_norm);
CREATE INDEX IF NOT EXISTS idx_items_published ON items(published_at);

CREATE TABLE IF NOT EXISTS runs (
  id          INTEGER PRIMARY KEY AUTOINCREMENT,
  task_id     INTEGER REFERENCES tasks(id) ON DELETE SET NULL,
  trigger     TEXT NOT NULL,                           -- scheduled / manual
  status      TEXT NOT NULL DEFAULT 'running',         -- running / success / partial / failed
  started_at  TEXT NOT NULL DEFAULT (datetime('now')),
  finished_at TEXT,
  error       TEXT,
  trace_json  TEXT                                     -- JSON 数组：本轮 Agent 执行轨迹与结构化明细
);

CREATE TABLE IF NOT EXISTS run_items (
  run_id        INTEGER NOT NULL REFERENCES runs(id) ON DELETE CASCADE,
  item_id       INTEGER NOT NULL REFERENCES items(id) ON DELETE CASCADE,
  score         REAL NOT NULL DEFAULT 0,
  score_detail  TEXT,
  state         TEXT NOT NULL DEFAULT 'candidate',     -- candidate / included / filtered
  filter_reason TEXT,
  PRIMARY KEY (run_id, item_id)
);

CREATE TABLE IF NOT EXISTS briefs (
  id              INTEGER PRIMARY KEY AUTOINCREMENT,
  trigger         TEXT NOT NULL,                       -- scheduled / manual
  task_id         INTEGER REFERENCES tasks(id) ON DELETE SET NULL,
  run_id          INTEGER,                             -- 关联 runs，用于读取过滤与评分明细
  status          TEXT NOT NULL DEFAULT 'ready',       -- generating / ready / degraded / failed
  digest          TEXT,
  missing_sources TEXT,
  read_at         TEXT,
  created_at      TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS brief_items (
  brief_id  INTEGER NOT NULL REFERENCES briefs(id) ON DELETE CASCADE,
  item_id   INTEGER NOT NULL REFERENCES items(id) ON DELETE CASCADE,
  section   TEXT,
  rank      INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (brief_id, item_id)
);

CREATE TABLE IF NOT EXISTS feedbacks (
  id          INTEGER PRIMARY KEY AUTOINCREMENT,
  item_id     INTEGER REFERENCES items(id) ON DELETE CASCADE,
  brief_id    INTEGER REFERENCES briefs(id) ON DELETE SET NULL,
  task_id     INTEGER,                                 -- 所属任务，便于按任务聚合反馈
  kind        TEXT NOT NULL,                           -- up / down / comment / to_chat
  comment     TEXT,
  target      TEXT,
  aggregated  INTEGER NOT NULL DEFAULT 0,
  created_at  TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS annotations (
  id          INTEGER PRIMARY KEY AUTOINCREMENT,
  item_id     INTEGER NOT NULL REFERENCES items(id) ON DELETE CASCADE,
  anchor      TEXT NOT NULL,                           -- JSON: 条目 ID + 文本片段，不存像素坐标
  stroke      TEXT,                                    -- 预留：仅在需要时存临时描边，不参与定位
  note        TEXT,
  action      TEXT,                                    -- up / down / comment / to_chat
  created_at  TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS preferences (
  id          INTEGER PRIMARY KEY AUTOINCREMENT,
  type        TEXT NOT NULL,                           -- keyword / source / topic / category / rule
  target      TEXT NOT NULL,
  task_id     INTEGER,                                 -- NULL=全局偏好；非空=仅作用于指定任务，防跨任务串味
  rule_text   TEXT,                                    -- 人话自然语言品味规则（为空时回退读取 target）
  pinned      INTEGER NOT NULL DEFAULT 0,              -- 1=用户显式置顶/确认，永不衰减
  paused      INTEGER NOT NULL DEFAULT 0,              -- 1=临时暂停，不参与当前权重但保留记录
  delta       REAL NOT NULL DEFAULT 0,
  status      TEXT NOT NULL DEFAULT 'active',          -- proposed / active / revoked
  evidence    TEXT,                                    -- JSON: 来源条目与时间
  expires_at  TEXT,
  created_at  TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS deep_dives (
  id          INTEGER PRIMARY KEY AUTOINCREMENT,
  item_id     INTEGER NOT NULL REFERENCES items(id) ON DELETE CASCADE,
  question    TEXT NOT NULL,
  content     TEXT NOT NULL,
  model       TEXT,
  created_at  TEXT NOT NULL DEFAULT (datetime('now')),
  UNIQUE (item_id, question)
);

CREATE TABLE IF NOT EXISTS settings (
  key   TEXT PRIMARY KEY,
  value TEXT NOT NULL
);

-- P1：可插拔 RSS / Atom 订阅源
CREATE TABLE IF NOT EXISTS rss_feeds (
  id          INTEGER PRIMARY KEY AUTOINCREMENT,
  name        TEXT NOT NULL,
  url         TEXT NOT NULL UNIQUE,
  tags        TEXT NOT NULL DEFAULT '[]',             -- JSON 数组
  enabled     INTEGER NOT NULL DEFAULT 1,
  created_at  TEXT NOT NULL DEFAULT (datetime('now'))
);

-- 1.3：节点事件追踪 —— 追踪清单（通用时刻表）
CREATE TABLE IF NOT EXISTS watchlists (
  id           INTEGER PRIMARY KEY AUTOINCREMENT,
  name         TEXT NOT NULL,
  source_file  TEXT,                                  -- 原始文件名（可空）
  description  TEXT,
  status       TEXT NOT NULL DEFAULT 'active',        -- active / paused
  rss_feed_ids TEXT NOT NULL DEFAULT '[]',            -- 该清单绑定的 RSS 订阅源 ID 列表 JSON
  created_at   TEXT NOT NULL DEFAULT (datetime('now'))
);

-- 1.3：节点事件追踪 —— 清单条目（通用事件时刻表）
CREATE TABLE IF NOT EXISTS watchlist_items (
  id               INTEGER PRIMARY KEY AUTOINCREMENT,
  watchlist_id     INTEGER NOT NULL REFERENCES watchlists(id) ON DELETE CASCADE,
  name             TEXT NOT NULL,                     -- 事件/节点名称
  category         TEXT,                              -- 事件类型：学术会议 / 行业发布 / 科技竞赛 / 资格考试 / 政策申报 等
  level            TEXT,                              -- 级别/标签：如 顶会 / 国家级 / 重点财报（可空）
  organizer        TEXT,                              -- 主办方 / 发布方
  notes            TEXT,                              -- 备注
  priority         TEXT NOT NULL DEFAULT 'normal',    -- focus 重点关注 / normal 普通追踪（全量持续追踪）
  recurring        INTEGER NOT NULL DEFAULT 1,        -- 1=周期性按年循环，0=一次性节点
  triage_reason    TEXT,                              -- AI 关注理由（一句话中文）
  state            TEXT NOT NULL DEFAULT 'UNLOCATED', -- UNLOCATED / DORMANT / APPROACHING / CONFIRMED / URGENT / EXPIRED
  estimated_window TEXT,                              -- 预计时间窗，如“每年 3-4 月”或“2026 年 Q3”
  estimated_month  INTEGER,                           -- 大致月份 1-12（可空）
  exact_start_at   TEXT,                              -- 精确开始日 YYYY-MM-DD（可空）
  exact_deadline   TEXT,                              -- 精确截止/发布日 YYYY-MM-DD（可空）
  verified_url     TEXT,                              -- 权威官网 / 公告链接
  latest_update    TEXT,                              -- 最新核验进展摘要
  last_checked_at  TEXT,
  next_check_at    TEXT,
  reminded_stage   INTEGER NOT NULL DEFAULT 0,        -- 已提醒阶段 0/7/3/1
  created_at       TEXT NOT NULL DEFAULT (datetime('now')),
  updated_at       TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE INDEX IF NOT EXISTS idx_watchlist_items_watchlist ON watchlist_items(watchlist_id);
CREATE INDEX IF NOT EXISTS idx_watchlist_items_state ON watchlist_items(state);

-- 2.1A：伴随对话 —— 会话与消息持久化
CREATE TABLE IF NOT EXISTS chat_sessions (
  id         INTEGER PRIMARY KEY AUTOINCREMENT,
  title      TEXT NOT NULL DEFAULT '新对话',
  created_at TEXT NOT NULL DEFAULT (datetime('now')),
  updated_at TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE TABLE IF NOT EXISTS chat_messages (
  id            INTEGER PRIMARY KEY AUTOINCREMENT,
  session_id    INTEGER NOT NULL REFERENCES chat_sessions(id) ON DELETE CASCADE,
  role          TEXT NOT NULL CHECK (role IN ('user', 'assistant')),
  content       TEXT NOT NULL DEFAULT '',
  contexts_json TEXT,                                 -- 该条消息挂载的上下文标签 JSON
  steps_json    TEXT,                                 -- 该条回复的执行步骤摘要 JSON
  draft_json    TEXT,                                 -- 任务草稿 JSON（建/改任务时）
  proposals_json TEXT,                                -- 2.2B 确认提案 JSON（状态变更卡片）
  created_at    TEXT NOT NULL DEFAULT (datetime('now'))
);

CREATE INDEX IF NOT EXISTS idx_chat_messages_session ON chat_messages(session_id, id);

-- 供应商配额台账：按本地日期统计每日与当月调用次数
CREATE TABLE IF NOT EXISTS provider_usage (
  provider_id TEXT NOT NULL,
  day         TEXT NOT NULL,
  count       INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (provider_id, day)
);
