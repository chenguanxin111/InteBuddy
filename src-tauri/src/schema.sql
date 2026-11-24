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
  error       TEXT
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
  type        TEXT NOT NULL,                           -- keyword / source / topic / category
  target      TEXT NOT NULL,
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
