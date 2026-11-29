# InteBuddy 技术架构与核心机制文档

本文档全面阐述 **InteBuddy** 当前版本的系统架构、Agent 编排机制、多源采集与配额治理、通用时刻表状态机、Copilot 协同、记忆进化以及桌面常驻守护机制。

---

## 1. 设计原则

1. **本地优先与隐私边界（Local-First）**：无自建云端服务器；任务配置、抓取内容、个人画像、偏好记忆、对话历史与 API 密钥全部持久化在本机 SQLite（`intebuddy.db`）。
2. **多步闭环而非单次 Prompt**：将情报生产拆解为「规划 → 并发采集 → 去重聚类 → 语义审校与缺口诊断 → 条件补搜 → 原文精读 → 分批综编 → 代码级防漏校对」，保证质量可控、结果可追溯、过程可随时中止。
3. **人机共治边界（Human-in-the-Loop）**：Copilot 对话助手对所有状态变更（建/改任务、改画像、写偏好、订阅 RSS、调整时刻表关注度）均以结构化**确认提案卡**形式提交用户微调确认，不越权直写数据库。
4. **成本与防茧房双重约束**：计费检索源统一走三级配额账本；个人画像默认处于均衡防茧房模式（`balanced`），全局与任务级品味偏好严格隔离。

---

## 2. 总体技术栈与分层架构

![图 1 InteBuddy 系统总体架构](figures/fig1_system_architecture.png)

| 层级 | 技术选型 | 核心职责 |
| --- | --- | --- |
| 交互展示层 | React 19 + TypeScript + Vite + `pdfjs-dist` | 三栏工作台（侧边导航、工作区视图、Copilot 对话侧栏）、历史轨迹回放、Markdown/长图导出 |
| 桌面桥接层 | Tauri v2 IPC + Event Bus | 类型安全的本地 Invoke 命令调用与实时事件流推送 |
| 核心编排层 | Rust + Tokio 异步运行时 | 情报 Agent 流水线、通用时刻表摸底与状态机、Copilot ReAct 引擎、网络优先后台调度 |
| 能力与治理层 | Reqwest + Quick-XML + Calamine + Winreg | 多 LLM 供应商优先级故障转移、三级配额账本、网页正文精读、多格式附件解析、系统托盘与自启动 |
| 数据持久化层 | SQLite（`rusqlite` bundled，WAL 模式） | 18 张本地关系表与启动幂等迁移、僵尸 `running` 任务自动收口 |

### 2.1 Tauri 实时事件总线

| 事件名 | 推送方向 | 用途 |
| --- | --- | --- |
| `run://progress` | Rust → UI | 实时推送情报任务各阶段状态、思考摘要、子查询明细与耗时，同时写入活跃轨迹快照 |
| `chat://step` / `chat://delta` / `chat://done` / `chat://error` | Rust → UI | Copilot 流式推理步骤、正文增量分片、提案卡与完成/中止回执 |
| `watchlist://progress` | Rust → UI | 时刻表后台批处理与两批自动摸底的实时条目进度 |
| `preference://proposed` | Rust → UI | 后台异步提炼出待确认品味规则时，在简报顶部弹出轻量确认条 |
| `tasks://changed` | Rust → UI | 任务增删改、调度执行或托盘操作后刷新前端列表与设定 |
| `brief://open` / `watchlist://open` | Rust → UI | 点击原生系统通知后唤起主窗口并直达指定简报或时刻表清单 |

---

## 3. 多阶段情报 Agent 闭环架构

![图 2 多阶段情报 Agent 闭环架构](figures/fig2_agent_pipeline.png)

情报执行引擎由 `src-tauri/src/runner.rs` 串联 `agent/planner.rs`、`agent/rerank.rs` 与 `llm.rs` 实现，进程级通过 `RUNNING_TASKS: HashMap<i64, Arc<AtomicBool>>` 防止同一任务并发重入，并支持全阶段协作式中止：

### 3.1 执行流水线各阶段设计

1. **Step 0 · 配额守门与 RSS 主题智能筛选**
   - 核验任务所选各情报源的启用状态、密钥完整性及日/月剩余配额；配额耗尽的源记录跳过并由其余可用源兜底。
   - 当任务启用 `rss` 且启用订阅源超过 12 路时，调用 `rss::select_feeds_for_task` 根据任务名称、目标、主题、关键词与关注角度打分筛选，优先保留用户自定义订阅源并按领域标签匹配预置源，单次上限 **12 路**，避免全量拉取无关分类源。
2. **Step 1 · 策略规划（Planner）**
   - 输入任务配置（`goal`、`angles`、`keywords`、`window_days`）、个人过滤偏好（`balanced` 仅注入阅读风格与噪音红线）、极性标注的生效偏好（显式区分 `【多推/偏好】` 与 `【少推/避开】`）、近 2 期简报历史标题（最多 12 条，用于跨期防重）以及各源预算 `providerBudgets`。
   - 为不同源生成互补子查询；若任务同时启用 `arxiv`，自动为通用 Web 搜索排除学术域名（`arxiv.org`、`researchgate.net` 等），实现学术论文与行业动态各司其职；模型不可用时自动降级规则拆词。
3. **Step 2 · 首轮并发检索**
   - 通过 `tokio::task::JoinSet` 并发发射所有允许的子查询。请求失败时自动回收并发占座次数，不浪费额度；单源异常跳过，不阻断主流程。
4. **Step 3 · 跨期去重、聚类与均衡抽样**
   - 按 `url_norm` 与 `title_fp` 过滤近 **30 天**内当前任务已推送过的条目及用户屏蔽词；排除营销软文与低质标题特征并计算规则初打分。
   - 对初打分候选执行**标题近重复聚类**，将同事件多源报道归并为 `mergedIds`，再按信源轮询保底 + 全局分数补齐策略抽取最多 **24 条**均衡候选进入语义审校。
5. **Step 4 · Map-Reduce 语义审校与缺口诊断（Rerank）**
   - 候选超过 10 条时自动启用 Map-Reduce：先分 2 批并发初审，再由终审模型跨批去重、精选入选条目、给出 `eventGroup` 与 `recommendReason`，同时诊断首轮 `missingAngles` 与需要精读的重点 `deepReadIds`。
6. **Step 5 · 条件触发 Round 2 反思补搜（硬上限 1 轮）**
   - 仅当首轮未降级且仍有可用有额信源时，满足以下任一条件才触发 Round 2：
     - 入选条目不足 6 条；
     - 缺失关注维度 `>= 2`（或缺失 1 个维度且入选未满 10 条 / 社区源超 2 席）；
     - 入选条目中社区源（知乎）占比过大或缺少一手新闻报道，需向上溯源首发一手消息。
   - 由独立轻量反思模型 `reflect_queries` 避开首轮淘汰原因生成针对性补搜词，并将时间窗放宽至 `2×`（上限 30 天）；补搜有新增候选时与首轮精选合并送入定稿审校（上限 18 条）。
7. **Step 6 · 精准原文精读（最多 5 篇）**
   - 优先抓取审校标出的 `deepReadIds` 正文（每篇截取 2500 字），不足 5 篇时从非 arXiv 入选条目中按摘要偏短规则补足。
   - 针对 Google 新闻跳转链接，先做离线 Base64 Protobuf 解包，失败再走在线 `batchexecute` 解析出真实原站 URL 后抓取正文；抓取失败时安全回退原摘要。
8. **Step 7 & 8 · Map-Reduce 深度简报综编与代码级 100% 防漏校对**
   - 入选超过 4 条时分 2 批并行撰稿，再由总编汇总归并为最多 4 个主题分组与 3–5 条核心判断 `keyPoints`。
   - 通过确定性 `reconcile_brief_digest` 剔除模型幻觉 ID 与重复条目，并将遗漏的入选条目自动补回「其他动态」分组，确保简报覆盖度 100%。

### 3.2 实时轨迹与全链路手动中止

- **实时轨迹与回放**：每一步状态变更通过 `RunTracer` 实时推送 `run://progress`，运行期间同步维护内存快照 `LIVE_TRACES`（打开/重载前端可通过 `get_active_run_traces` 立即恢复进度），完成后写入 `runs.trace_json` 供历史期数按步展开回放。
- **全链路随时中止**：`stop_task_run(id)` 将对应任务的 `AtomicBool` 置位；所有网络并发阶段（`fetch_queries`、`deep_read_selected`）通过 `tokio::select!` 捕获信号并调用 `JoinSet::abort_all()`，所有长耗时 LLM 调用阶段同样通过 `tokio::select!` 竞争取消，立即中断执行并将当前轨迹保存至失败记录。

---

## 4. 多源情报采集与三级配额治理

![图 3 多源情报采集与三级配额治理](figures/fig3_multisource_quota.png)

### 4.1 情报源适配器矩阵

系统在 `src-tauri/src/providers/` 内置统一 `SearchRequest` 接口，接入以下信源并预留 `CustomCli` 架构扩展槽：

| 适配器 ID | 分类 | 密钥要求 | 默认状态 | 关键特性 |
| --- | --- | --- | --- | --- |
| `arxiv` | 英文学术 | 零密钥 | 启用 | Atom 接口；自动限定仅使用英文学术短语，时间窗兜底 |
| `google_news` | 实时新闻 | 零密钥 | 启用 | 中英文自动路由（`zh-CN` / `en-US`）；支持离线 Protobuf 解包与 `batchexecute` 分段 JSON 帧在线解析原站 URL |
| `rss` | 订阅源 | 零密钥 | 启用 | 内置五分类（科技/体育/游戏/政经/娱乐）共 39 个预置源 + 自定义源；支持任务主题筛选与时刻表批内预拉缓存 |
| `zhihu_site` | 中文社区 | 需密钥 | 启用 | 知乎站内搜索，支持本地时间窗过滤；另支持条目级知乎直答深挖（每日 100 次额度） |
| `zhihu_global` | 全网搜索 | 需密钥 | 启用 | 支持域名白名单、实时/全库切换 |
| `brightdata` | SERP 检索 | 需密钥 | 可选启用 | 支持 `news`（简报默认）与 `web`（时刻表摸底强制覆写，避免漏掉官网招考/报名公告）双模式 |
| `tavily` | Agent 检索 | 需密钥 | 可选启用 | 支持干净摘要与域名包含/排除列表 |
| `exa` | 语义检索 | 需密钥 | 可选启用 | 擅长英文一手博客与官方公告检索 |

### 4.2 三级配额账本（Quota Ledger）

针对计费搜索源（`brightdata`、`tavily`、`exa`），`providers/quota.rs` 维护统一账本 `provider_usage`（跨情报任务、时刻表核验与 Copilot 即时检索共享计量）：

- **三级上限**：月度总额度（`monthly_quota`）、每日软上限（`daily_quota`）、单次任务每源上限（`per_task_limit`），配置 `0` 表示不限制。
- **并发占座与回收**：发射批前取三者剩余最小值为准预先占座；仅在 HTTP 2xx 有效响应时调用 `record_usage` 记账 +1；请求超时或错误自动回收本次占座。

---

## 5. 通用时刻表状态机与后台守护机制

![图 4 人机记忆进化与桌面网络优先守护](figures/fig4_copilot_memory_daemon.png)

### 5.1 通用时刻表架构（`src-tauri/src/watchlist/`）

- **通用事件建模**：适用于竞赛、学术会议截稿、资格考试、政策申报、行业发布会等一切含时间节点的事件追踪；采用统一的 `focus`（重点关注）/ `normal`（普通追踪）二元关注度模型与 `recurring`（周期按年循环 / 一次性事件）标记。
- **创建即智能绑定 RSS 与自动摸底**：支持文本与 Excel / CSV / PDF / 图片等多格式解析导入；创建清单时自动匹配关联 RSS 源存入 `watchlists.rss_feed_ids`，并在后台自动发起**两批（每批 5 条，共 10 条）**摸底，同批共享预拉 RSS 缓存，同时暴露 `stop_watchlist_probe` 支持随时暂停摸底。
- **纯函数状态机与周期结转**（`state_machine.rs`）：
  - 核心状态：`UNLOCATED`（待摸底）→ `DORMANT`（未发布/休眠等待）→ `APPROACHING`（临近预计月份前 35 天窗口）→ `CONFIRMED`（命中明确日期）→ `URGENT`（距截止 `<= 7` 天每日复核）→ `EXPIRED`（已过期）。
  - 周期性事件过期后自动按预计月份提前 45 天重算下一周期唤醒时间；一次性事件过期后归档停止调度。
  - **阶梯提醒**：仅当提醒阶梯严格升级（`7` 天 → `3` 天 → `1` 天）时发送原生系统通知，不重复骚扰；今日总览顶部同时汇总展示未来 14 天临近截止事件。

### 5.2 桌面常驻、自启动与网络优先调度（`scheduler.rs` / `autostart.rs`）

- **开机自启动与静默驻留**：`autostart.rs` 默认开启 `app.autoStart`，在非调试构建下同步写入当前用户注册表 `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\InteBuddy`（附带 `--autostart` 参数）。自启动拉起时忽略可见窗口恢复并直接隐藏至系统托盘。
- **启动状态修复**：`db::init` 启动时自动将历史异常退出残留的 `runs.status = 'running'` 收口为 `failed`，防止调度页假死。
- **网络连通性优先于任务触发时间**：
  - 后台双调度器（情报任务常态 30 秒轮询，时刻表常态 15 分钟轮询）仅在检测到**存在到期任务或待核验条目**时，才并发探测 3 个国内外轻量 HTTP 端点（MIUI / Baidu / Cloudflare，3–4 秒超时）。
  - **离线保护**：网络未连通时不触发任务、不推进 `next_run_at`、不触发时刻表 6 小时失败退避，并将探测间隔缩短为 **10 秒（情报任务）/ 30 秒（时刻表）**，待联网后立即自动补跑；批执行中途断网同样保留剩余计划。

---

## 6. Copilot 协同与防茧房记忆进化

### 6.1 Copilot ReAct 工具集（`agent/copilot.rs`）

Copilot 接入统一流式接口 `stream_chat_with_tools`（支持多 LLM 优先级故障转移、中途停止，以及针对不支持 `tools` 字段模型的纯文本降级兜底），暴露 13 个本地工具：

- **只读检索与分析类**：`search_intel`、`fetch_webpage`、`deep_dive_with_zhihu`、`query_watchlist`、`get_brief_detail`、`discover_rss`
- **人机确认提案类（返回卡片，不直写库）**：`propose_task_change`、`propose_preference_update`、`propose_profile_update`、`propose_watchlist_triage`、`propose_watchlist_create`、`propose_rss_feeds`
- **任务控制类**：`control_task`（支持用户对话直接触发暂停、恢复或调度）

### 6.2 品味记忆与防茧房机制

- **结构化画像（`UserProfile`）**：含身份背景、核心兴趣、阅读风格、噪音红线与防茧房模式（默认 `balanced` 均衡模式，`focused` 深度个性化模式）。`balanced` 下跨领域任务仅继承阅读风格与噪音红线，避免被个人身份强行收窄视角。
- **反馈驱动品味提炼**：用户对简报条目的赞/踩（支持乐观更新与序号防错位）及划词批注毫秒级落库后，在后台异步提炼为带任务归属的自然语言规则，推送顶部轻量建议条由用户决定启用、编辑或暂不；所有规则支持在「记忆页」置顶常驻（不衰减）、暂停或撤销。

---

## 7. SQLite 数据模型概览

完整建表脚本见 `src-tauri/src/schema.sql`，由 `db::init` 在应用首次启动时自动执行并在后续版本平滑执行增量 `ALTER TABLE` 迁移：

- **监控任务与产出**：`topics`、`tasks`、`task_terms`、`task_topics`、`items`、`runs`、`run_items`、`briefs`、`brief_items`、`deep_dives`
- **用户反馈与记忆**：`feedbacks`、`annotations`、`preferences`、`settings`
- **通用时刻表与信源治理**：`watchlists`、`watchlist_items`、`rss_feeds`、`provider_usage`
- **伴随式对话持久化**：`chat_sessions`、`chat_messages`
