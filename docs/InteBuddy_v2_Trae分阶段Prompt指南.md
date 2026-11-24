# InteBuddy v2 · Trae + DeepSeek 分阶段开发 Prompt 指南

> 本指南严格对应《InteBuddy v2 需求与功能分析规格书》，专为 **Trae + DeepSeek** 协作场景优化。  
> 共 **4 个阶段、9 个原子 Prompt**，每步聚焦小而清晰的模块边界，避免单次改动过大导致编译炸裂或破坏已有功能。

---

## 使用前必读：让 Trae + DeepSeek 稳如老狗的 4 条铁律

1. **一阶段一对话**：每执行完一个 Prompt 并验证通过后，**新建一个 Trae 对话**再发下一个 Prompt，防止历史上下文过长导致模型“遗忘”或胡改旧代码。
2. **先审方案再放行**：每个 Prompt 里我都加了“先列出修改文件清单和接口设计，再动手实现”，遇到 Trae 想大改无关文件时立刻叫停。
3. **每步必过“三道关”**：每次改完必须在终端跑通：
   * `cd src-tauri && cargo test --lib`（Rust 编译 + 单元测试）
   * `npm run build`（TypeScript 类型检查 + 前端打包）
   * 启动 `npm run tauri dev` 手动点一遍该步的验收项，通过后立刻 `git commit` 并打标签！
4. **顺手攒大作业高分证据**：每一步文末我都标了 **📸 作业留痕建议**。遇到 Trae 写错、报错或没达到预期时**千万别删掉重来**——立刻截屏保存报错和你的纠错追问，这正是大作业里最值钱的 15 分（问题处理）+ 15 分（指令记录）素材。

---

## 阶段 P0：止血重构与地基补齐

> **本阶段目标**：先修掉 v1 代码里的 4 个致命逻辑 Bug，把 1776 行的 `src/App.tsx` 拆干净，并补齐历史简报、已过滤恢复和设置页知乎 Key 等基础短板。

### Prompt 0.1｜修复 v1 四个核心逻辑 Bug 并补齐单元测试

> **发给 Trae 前**：建议先复现一次 v1 的重复推送或草稿劫持现象并截图，作为作业报告“修复前佐证”。

```markdown
请你先阅读 `src-tauri/src/runner.rs`、`src-tauri/src/arxiv.rs`、`src-tauri/src/items.rs` 和 `src/App.tsx`（第 469-550 行），先列出改动计划，确认无误后再修改代码。

本次只做以下 4 项精准 Bug 修复与单元测试补充，不要大改 UI 布局：

1. **修复 arXiv 双重引号检索 Bug 与中文词过滤**
   - 现状问题：`runner.rs` 把关键词拼成了 `all:"kw1" OR all:"kw2"`，传给 `arxiv::search` 后又包了一层 `all:"{query}"`，导致实际发给 arXiv 的查询语法错误；且中文关键词直接发给 arXiv 无法命中论文。
   - 修复要求：
     - 在 `arxiv.rs` 中区分：如果传入的 query 已经包含 `all:` / `ti:` / `abs:` 字段语法则直接使用，否则再包装为 `all:"..."`；
     - 在 `runner.rs` 中构造 `arxiv_query` 时，优先筛选包含英文字母/ASCII 的关键词（最多取 5 个）用 `OR` 连接；如果任务关键词全是中文，跳过 arXiv 并在日志中记录原因（不要传纯中文或空串）。

2. **修复跨期去重失效（违反“同一任务连续执行两次不重复推送”）**
   - 现状问题：`runner.rs` 的 `run_task` 里，对数据库已存在的 `url_norm` 仅跳过 `insert_many`，但仍将其加入 `with_ids` 参与打分和本期简报生成，导致重复推送旧内容。
   - 修复要求：
     - 新增辅助查询：检查该条目在最近 30 天内是否已进入过 `brief_items`（按 `url_norm` 或 `title_fp` 匹配）；
     - 若近 30 天已推送过，则记入 `run_items`（`state = 'filtered'`, `filter_reason = '近30天已推送，自动去重'`），不再进入本期打分与简报。

3. **修复营销硬过滤误杀正常行业新闻**
   - 现状问题：`runner.rs` 的 `MARKETING` 硬杀词包含 `"课程"`、`"限时"`、`"推广"`、`"广告"`，会把“OpenAI 推出广告业务”“高校 AI 课程”等正常新闻直接删掉。
   - 修复要求：
     - 硬过滤仅保留强导流特征词（如 `"加微信"`、`"加v"`、`"扫码领"`、`"免费领取"`、`"代写"`、`"私信我"`、`"点击领取"`、`"限时优惠"`）；
     - 将 `"课程"`、`"推广"`、`"广告"` 等词移到 `score_item` 的软质量扣分（如扣 0.15 分），避免硬误杀。

4. **修复前端未确认草稿劫持所有后续对话的死锁 Bug**
   - 现状问题：`src/App.tsx` 的 `send()` 里只要历史消息存在未确认的 `draft`，用户后续发的任何问题都会强行进入 `refine_draft`，且原地覆盖原气泡文字。
   - 修复要求：
     - 移除 `if (pending && pending.draft)` 的强制劫持逻辑，让后续消息正常走 `chat_turn`；
     - 在草稿卡片上增加「按此草稿微调」的显式状态切换，或只有用户显式点击“微调当前草稿”时才调用 `refine_draft`，且回复应以新气泡追加展示，不再静默篡改历史气泡。

5. **验证与单元测试**
   - 为 `arxiv.rs` 的查询构造、`runner.rs` 的近 30 天去重过滤与营销软扣分补充 Rust 单元测试；
   - 修改完成后运行 `cargo test --lib` 和 `npm run build`，确保全部通过且无警告错误。
```

* **📸 作业留痕建议**：截下 `cargo test --lib` 通过界面、以及同一任务连续点两次“立即执行”时第二次不再出现重复链接的对比图。
* **Git Tag 建议**：`git tag v1.1-p0-bugfixes`

---

### Prompt 0.2｜拆分巨石 `App.tsx` + 补齐历史简报、已过滤恢复与完整基础配置

```markdown
当前 `src/App.tsx` 已有 1700+ 行，非常不利于后续迭代，同时缺少历史简报、已过滤条目查看恢复、知乎密钥 UI 配置和任务完整参数配置。请先给出目录拆分方案和新增 Tauri 命令清单，再分步实施。

### 一、前端模块化重构（保持清爽优雅的浅色阅读工作台风格）
将 `src/App.tsx` 拆分为清晰的目录结构：
- `src/types.ts`：统一类型定义
- `src/api/tauri.ts`：所有 `invoke` 与 `listen` 封装
- `src/components/`：`Sidebar.tsx`、`BriefArticle.tsx`、`FilteredDrawer.tsx`、`TaskEditorModal.tsx`、`ChatPanel.tsx`、`DraftCard.tsx`
- `src/views/`：`BriefView.tsx`、`ItemsView.tsx`、`MemoryView.tsx`、`SettingsView.tsx`
- 清理冗余入口：合并左侧最窄活动栏与侧栏底部重复的「记忆」「设置」按钮，保留单一清晰导航。

### 二、简报与任务交互补全
1. **点击左侧任务直接切到该任务的简报视图**（不再弹出写着“要修改请新建对话”的只读弹窗）：
   - 左侧顶部新增固定项 **「☀ 今日总览」**（展示今日所有任务新生成的合并简报视图）；
   - 点击任意任务 → 主区展示该任务的最新简报，顶部工具栏提供：**历史期数下拉切换**、`立即执行`、`编辑任务`（直接复用 `DraftEditor` 编辑全部字段并保存）、`暂停/恢复`、`删除`；
   - 后端新增命令：`list_briefs(task_id: Option<i64>, limit: Option<u32>)`、`get_today_merged_brief()`、`toggle_task_status(id: i64)`。
2. **「已过滤条目」可查看可恢复 + 「推荐理由」透明展示**：
   - 后端新增 `list_filtered_items(brief_id: i64)` 与 `restore_filtered_item(brief_id: i64, item_id: i64)`（把恢复的条目补进当前简报并置顶或单独分组展示），并在 `BriefItemView` 中附带 `scoreDetail`；
   - 前端简报底部增加可折叠的「已过滤（N 条）」区块，每条显示标题、来源、具体 `filter_reason` 和「恢复到本期」按钮；每条入选情报卡片增加轻量展开「为什么推荐给我」，用人话展示来源权威度、新鲜度、关键词命中和偏好加减分。

### 三、基础配置补全（后端 `settings.rs` / `tasks.rs` / `scheduler.rs` / `tray.rs` + 前端 `SettingsView.tsx`）
1. **模型服务设置**：在原有 Base URL / Model / API Key 基础上，新增勾选框 **「该模型支持视觉输入（Vision，用于解析上传的图片）」**（持久化到 `settings` 表键 `llm.supportsVision`，默认 `false`）。
2. **知乎开放平台配置**：支持在设置页填写并保存 `zhihu.accessSecret`（界面脱敏只显末 4 位，后端读取优先查 SQLite `settings`，其次回退 `.env.local`），并提供「测试知乎连通」按钮。
3. **后台与静默时段配置**：将 `scheduler.rs` 中硬编码的 `22:00-08:00` 改为可配置（开关 + 起止小时，存 `settings` 表）；修复 `tray.rs` 中禁用的「暂停全部 / 恢复全部」菜单项，使其真正生效。
4. **任务完整参数**：`TaskDraft` 与 `DraftEditor` 补齐 `timeWindowDays`（默认 7）、`maxPerSource`（默认 20）以及每周执行可选星期几（`freqDays`），落库生效。

改完后请运行 `cargo test --lib` 和 `npm run build` 验证无编译和类型错误。
```

* **📸 作业留痕建议**：截下拆完后的目录树、历史简报切换、已过滤列表恢复按钮、设置页知乎密钥测试与视觉开关。
* **Git Tag 建议**：`git tag v1.2-p0-refactor-config`

---

## 阶段 P1：双引擎核心智能与可插拔情报源

> **本阶段目标**：把“空壳爬虫”升级为真正懂策略的 **双引擎个人情报官**——可插拔多情报源 + Agent 自主抓网页 + 动态节奏竞赛时刻表。

### Prompt 1.1｜可插拔情报源供应商中心 + Agentic 网页抓取工具

```markdown
我们要解耦目前写死在 `runner.rs` 里的知乎/arXiv 抓取，建立可插拔的情报源供应商中心（Provider Registry），并增加 Agent 自主网页正文抓取工具 `fetch_webpage`。请先列出新增 Rust 模块结构与数据库设置键，再实现。

### 一、可插拔情报源框架（`src-tauri/src/providers/`）
1. 定义统一的 `ProviderMeta` 与检索入参 `SearchRequest`（含 `query`、`limit`、`since_secs: Option<i64>`、`domains: Vec<String>`、`search_db: Option<String>`）及返回 `Vec<NewItem>`。
2. 落地以下供应商适配器：
   - `arxiv.rs`（内置零密钥）：学术论文源；
   - `rss.rs`（内置零密钥）：使用 `reqwest` + `quick-xml` 解析标准 RSS 2.0 和 Atom 订阅源，支持用户在设置中维护多个订阅源（URL、名称、标签、启用状态，存 `rss_feeds` 表）；
   - `zhihu.rs`（可配 Key）：
     - 补齐 `zhihu_site` 的**本地时间窗过滤**（按 `published_at >= since` 过滤，解决站内不支持时间参数的实测问题）；
     - `zhihu_global` 支持可选 `domains`（拼接 `Filter` 中的 `host` 域名白名单）与 `search_db`（`realtime` / `all`）；
     - 新增每日直答调用计数统计（存在 `settings` 或新表，方便前端展示今日已用/100）；
   - `tavily.rs`（可配 Key）：对接 Tavily Search API（`POST https://api.tavily.com/search`），支持时间窗、域名包含过滤与 `search_depth`；
   - `exa.rs`（可配 Key）：对接 Exa Search API（`POST https://api.exa.ai/search`），支持 `startPublishedDate`、`includeDomains` 与 `contents.text`；
   - **架构扩展槽**：在 `ProviderKind` 枚举与元数据中预留 `CustomCli` 类型（附注释说明用于未来扩展外部 CLI/MCP 情报源，如 Grok CLI），本阶段不实现真实子进程执行。
3. 提供 Tauri 命令：`list_providers`、`save_provider_config`、`test_provider(id)`、`list_rss_feeds`、`save_rss_feed`、`delete_rss_feed`。

### 二、Agent 自主网页抓取工具（`src-tauri/src/tools/web_fetch.rs`）
- 实现 `fetch_webpage(url: &str, max_chars: usize) -> Result<FetchedPage, String>`（返回 `title`、`text`、`final_url`）：
  - 仅允许 `http://` 和 `https://`，超时 15 秒，带合理 User-Agent；
  - 清洗 `<script>`、`<style>`、`<nav>`、`<footer>` 与 HTML 标签，压缩空白，截取前 `max_chars`（默认 4000 字）干净正文；
  - 抓取失败返回清晰错误信息，绝不 panic。

### 三、前端「设置中心 → 情报源中心」页签
- 以清晰卡片展示所有供应商：启用开关、状态标签（内置可用 / 已配置 / 未配置）、支持能力标签（时间过滤 / 域名白名单 / 中英文）、Key 输入（脱敏）、一键连通测试；
- 独立区块管理 RSS 订阅源列表（新增/测试/删除）；
- 任务编辑器中的“信源勾选”改为动态读取当前启用的供应商列表，而不是硬编码数组。

完成后运行 `cargo test --lib`（含 RSS XML 解析、HTML 清洗提取单测）与 `npm run build`。
```

* **📸 作业留痕建议**：截下「情报源中心」配置页、Tavily/Exa/知乎/RSS 连通性测试结果。
* **Git Tag 建议**：`git tag v1.3-p1-providers`

---

### Prompt 1.2｜升级流式日报引擎（Plan → Multi-Search → Fetch → Semantic Rerank → Brief）+ 实时进度

```markdown
请升级 `src-tauri/src/runner.rs` 与 `src-tauri/src/llm.rs`，将流式领域日报任务从“前 2 个词盲搜 + 线性切 8 条”升级为真正具备策略规划、自主补抓和语义重排的 Agentic 情报引擎，并向前端推送实时进度。先列出数据流与 Prompt 设计再动手。

### 一、实时执行步骤推送
- 定义事件 `run://progress`，载荷 `{ taskId, step, status: "running"|"done"|"warn", detail }`；
- 前端在主视图顶部显示流畅的实时进度条/折叠步骤列表（例如：`① 正在规划多路检索策略 → ② 并发抓取 知乎/Tavily/arXiv 共 32 条 → ③ 跨期去重与硬过滤后剩 14 条 → ④ 自主抓原文核验 2 条 → ⑤ 语义重排与撰稿中…`），消除干等。

### 二、Agentic 搜集与编排 6 步流水线
1. **Step 1 · 查询策略规划（DeepSeek JSON）**：
   - 输入：任务名称、主题、用户关键词、屏蔽词、可用供应商列表及其能力、生效的个人画像与任务偏好摘要（预留字段，暂可为空）。
   - 输出 3–5 组互补的子查询计划：`[{ providerId, query, domains?, reason }]`（自动做到中文源用中文词、arXiv/英文源用英文词，多维度覆盖而非只搜前 2 个词）。
   - 若规划调用失败，优雅降级为规则拆词（绝不阻塞）。
2. **Step 2 · 并发多源抓取**：
   - 按规划调用 `providers` 并发抓取（使用 `futures::future::join_all` 或 `tokio::task::JoinSet`，单源失败记录进 `missing_sources` 而不中断）。
3. **Step 3 · 跨期增量去重 + 硬规则过滤**：
   - 执行近 30 天已推送去重 + 显式屏蔽词/强导流/首页过滤，被拦条目完整写入 `run_items` 供「已过滤」查看恢复。
4. **Step 4 · 自主网页补抓（Agentic Web Fetch）**：
   - 对初步规则打分靠前但摘要过短（如 `< 80` 字）或疑似截断的 Top 3 候选，自动调用 `tools::web_fetch::fetch_webpage` 补抓正文片段（记录进度事件“已自主抓取 2 篇原文补充细节”），失败则保留原摘要。
5. **Step 5 · LLM 批量语义审校、去重聚类与重排（Top 20 → 精选 N 条）**：
   - 一次调用 DeepSeek，输入 Top 20 候选（含补抓正文片段）+ 任务目标 + 偏好规则：
     - 判定低质/跑题边界噪音并给出人话过滤理由（记入 `run_items` 的 `filtered`）；
     - 识别跨源报道同一事件的条目，合并归组（保留多个来源链接）；
     - 给出精选排序和每条的 `recommendReason`（为什么推荐给我）。
   - **自我反思补搜（最多 1 轮）**：如果入选条目 `< 2` 且原始抓取非空或过少，自动向 DeepSeek 要 1–2 个放宽后的补搜查询再跑一次补充检索，在进度日志中注明。
   - 若重排调用失败，降级为纯规则打分并在简报中标明。
6. **Step 6 · 生成决策级简报**：
   - 保持严谨防幻觉约束（不编造事实、日期、链接），输出顶部 3–5 条要点 + 按主题/事件分组条目 + 探索位标注（可在设置关闭）。

完成后运行 `cargo test --lib` 和 `npm run build`，并给出本地实测一个主题（如“AI 模型发布动向”）的验证步骤。
```

* **📸 作业留痕建议**：录屏或连拍“实时步骤进度条”（展示多路规划、自主抓正文、反思补搜）以及新版简报 vs 旧版简报质量对比图！
* **Git Tag 建议**：`git tag v1.4-p1-agentic-brief`

---

### Prompt 1.3｜节点事件追踪引擎：多格式文件导入 + 画像预分级 + 动态节奏状态机

```markdown
现在要落地 InteBuddy 最核心的差异化功能：**节点事件追踪引擎（如学校数十上百项竞赛名单的智能时刻表）**。请先设计 SQLite 表结构迁移方案、文件读取工具边界和动态状态机逻辑，再分步编码。

### 一、数据库结构（`schema.sql` + `db.rs` 增量迁移）
新增两张表：
1. `watchlists`（追踪清单，如“校级认定学科竞赛名单”）：`id, name, source_file, description, status(active/paused), created_at`
2. `watchlist_items`（清单内的每一项事件）：
   - `id, watchlist_id, name, category, level, organizer, notes`
   - `priority`：`P0`（重点盯防）/ `P1`（一般关注）/ `P2`（暂不关注）
   - `triage_reason`：AI 结合个人画像给出分级的理由
   - `state`：`UNLOCATED` / `DORMANT` / `APPROACHING` / `CONFIRMED` / `URGENT` / `EXPIRED`
   - `estimated_window`（如 `"每年 3-4 月"`）、`estimated_month`（1-12，可空）
   - `exact_start_at`、`exact_deadline`、`verified_url`（沉淀的权威官网/通知链接）、`latest_update`（最新核验摘要）
   - `last_checked_at`、`next_check_at`、`reminded_stage`（记录已提醒到前 7/3/1 天，防重复轰炸）

### 二、内置多格式文档读取工具（`read_document`，零外部 Python 依赖）
1. 后端 Rust 支持：
   - `.txt` / `.md` / `.csv`：自动识别 UTF-8 与 GBK（引入 `encoding_rs`）；
   - `.xlsx` / `.xls`：使用纯 Rust `calamine` crate 读出所有工作表的表头与行数据；
   - `.docx`：使用 `zip` + 已有 `quick-xml` 解压提取 `word/document.xml` 段落与表格文本。
2. 前端辅助解析（避免 Rust C++ 编译风险）：
   - `.pdf`：前端引入 `pdfjs-dist` 在本地提取纯文本页内容后传给后端入库解析；
   - `.jpg` / `.png`：检查后端 `llm.supportsVision` 设置：
     - 若为 `false`：直接弹窗/提示“当前配置的模型未开启视觉输入，暂不支持直接读取图片；请在「设置 → 模型服务」中切换支持视觉的模型并勾选「支持视觉输入」，或改传 Excel/CSV/PDF/Word/文本文件”；
     - 若为 `true`：将图片转为 `data:image/...;base64,...`，按 OpenAI 兼容 `image_url` 消息格式发给模型提取竞赛/事件清单。
3. **分块抽取 + 画像预分级**：
   - 若解析出的文本/表格超过 30 行，自动分批（如每 25–30 行一批）调用 DeepSeek 抽取结构化条目，并结合当前「个人画像」输出推荐的 `priority (P0/P1/P2)` 与 `triage_reason`；
   - 支持预览确认后全量入库。

### 三、动态节奏状态机与限流调度（`src-tauri/src/watchlist.rs` + 接入 `scheduler.rs`）
1. **状态流转与下一次巡检时间计算（纯函数，必须写完整单元测试）**：
   - `P2` 条目：`next_check_at = NULL`，不自动消耗检索额度；
   - `UNLOCATED`：单批限流摸底（默认每轮最多查 `K = 5` 条，优先 `P0`），调用可用搜索源定位大致月份与官网 URL：
     - 找到确切本周期截止日 → 转 `CONFIRMED`（若 ≤ 7 天直接转 `URGENT`）；
     - 只定位到大致月份：距预计月份 > 35 天 → 转 `DORMANT`（30 天后再巡检）；≤ 35 天 → 转 `APPROACHING`（每 3 天加密巡检）；
   - `DORMANT`：日历进入预计月份前 35 天自动切换 `APPROACHING`；
   - `APPROACHING`：优先用 `fetch_webpage(verified_url)` 或限定官网域名定向搜索，精准锁定报名开启/截止日和链接；
   - `CONFIRMED` / `URGENT`：距 `exact_deadline` 为 7 天、3 天、1 天时分别触发一次系统桌面通知（遵循静默时段），超期后转 `EXPIRED` 并可预测滚动至下一年度 `DORMANT`。
2. **手动触发**：支持用户对单个条目点「立即核验」，或对整个清单点「分批摸底（本次查 5 项）」，实时推送进度事件。

### 四、前端「时刻表清单」视图与「今日总览」提醒横幅
- 左侧导航新增「时刻表清单」分组，点击进入后支持：
  - 顶部上传文件按钮（支持拖拽 `.xlsx/.csv/.md/.txt/.docx/.pdf/.jpg/.png`）或直接粘贴清单文本；
  - 按状态（即将截止 / 临近窗口 / 已锁定 / 远期休眠 / 待摸底）和分级（P0 / P1 / P2）筛选；
  - 一键切换单条/批量优先级、查看 AI 分级理由、一键核验、打开沉淀官网；
- 在「今日总览」顶部增加 **⚡ 近期关键节点倒计时横幅**，置顶展示 14 天内截止或新捕获报名通知的 `P0/P1` 事项。

完成后运行 `cargo test --lib`（必须覆盖状态机流转、CSV/XLSX 解析单测）和 `npm run build`。
```

* **📸 作业留痕建议**：准备一份真实的学校竞赛 Excel/CSV 表，截下“导入解析 + AI 按专业自动分 P0/P1/P2”、“分批摸底后不同竞赛自动进入休眠/临近加密/锁定状态”、“未开视觉开关上传图片时的友好提示”。
* **Git Tag 建议**：`git tag v1.5-p1-watchlist-engine`

---

## 阶段 P2：ChatGPT 桌面端式伴随交互

> **本阶段目标**：做出流畅、统一、像 ChatGPT 桌面端一样的伴随式 AI 对话体验，且真正能“动嘴操控系统”。

### Prompt 2.1｜统一伴随式流式对话栏 + 多轮记忆 + 划词完整条目上下文

```markdown
请升级右侧伴随式 AI 对话体验，使其像 ChatGPT 桌面端一样自然流畅，并彻底消除当前割裂的“右侧对话 + 独立深挖抽屉”双入口。请先说明流式事件协议和前后端改动清单再实现。

### 一、统一伴随入口 & 取消独立深挖抽屉
- 移除原先独立的“深度挖掘右侧抽屉”；
- 简报条目上的「深挖」按钮改为：展开右侧伴随对话栏，自动挂载该条目上下文，并直接发起一条“请深度解读这条情报的关键结论、影响与值得追踪的线索”的对话请求；
- 保留 `Ctrl+J` 快捷键和顶部按钮一键滑出/收起右侧伴随对话栏，并支持拖拽调节侧栏宽度（记忆到 `localStorage`）。

### 二、SSE 流式输出 + 思考/执行步骤折叠条
- 后端 `llm.rs` 新增流式聊天实现 `stream_chat`（`stream: true`，逐行解析 SSE `data: {...}` 增量 `delta.content`）；
- 通过 Tauri Event 向前端推送：
  - `chat://step`：`{ requestId, label, status }`（展示工具调用或搜索步骤，渲染在 AI 气泡顶部可折叠区块）；
  - `chat://delta`：`{ requestId, content }`（前端实时流式拼接渲染 Markdown，使用轻量 Markdown 渲染器如 `marked` 或安全组件展示标题、列表、加粗与可点击链接）；
  - `chat://done` / `chat://error`。
- 支持前端点击「停止生成」中断当前流式请求。

### 三、真正的多轮对话记忆 + 当前阅读视角自动感知
- 后端新建 `chat_sessions` 与 `chat_messages` 表（或完整持久化会话），调用 LLM 时附带当前会话最近 12 条消息作为 `messages` 历史，彻底解决单轮失忆问题；
- 侧栏顶部支持「新建对话」和「历史会话切换」；
- 每次发消息时，前端自动附带轻量 `activeViewContext`（用户当前正在看哪份简报的标题与要点列表，或正在看哪个竞赛清单），这样用户直接问“今天第 2 条是什么意思？”无需再手动点任何按钮。

### 四、划词入对话增强（携带选句 + 完整所属条目上下文）+ 正文高亮
- 当用户在简报正文中拖选任意句子，浮出工具条：`加入对话` / `赞` / `踩` / `批注`；
- **关键要求**：点击 `加入对话` 时，输入框上方挂载清晰胶囊（如 `原句 · 所属条目标题`），底层传给 AI 的结构化上下文**必须同时包含**：
  1. `selectedQuote`：用户划选的原句；
  2. `parentItem`：所属情报条目的完整标题、完整摘要、来源、发布时间、原文链接及所属任务名；
- 已保存批注的原句，在简报正文中自动用柔和暖色底纹高亮渲染，点击高亮可查看/删除对应批注。

完成后运行 `cargo test --lib` 和 `npm run build` 验证。
```

* **📸 作业留痕建议**：截下右侧流式输出 + 折叠步骤条、划词选中一句点“加入对话”后 AI 同时结合整条情报准确回答的效果图、正文高亮批注图。
* **Git Tag 建议**：`git tag v1.6-p2-streaming-chat`

---

### Prompt 2.2｜对话操控系统（DeepSeek Function Calling / Tool Calling）

```markdown
请在 Prompt 2.1 的统一伴随式流式对话基础上，为对话参谋接入 OpenAI 兼容的 Function Calling / Tool Calling（兼容 DeepSeek `tools` 协议），让用户能通过自然语言直接驱动情报官干活，同时严守“只读查询自动执行、状态变更必须经卡片确认”的非黑盒原则。请先列出所有工具的 JSON Schema 和循环保护机制再实现。

### 一、Tool Calling 编排循环（`src-tauri/src/agent/copilot.rs`）
- 单轮对话最多允许执行 4 次工具调用迭代（防死循环）；
- 每触发一次工具调用，立即通过 `chat://step` 向前端推送可视化进度（如 `🔍 正在调用 Tavily 搜索「固态电池 2026 量产进展」…`、`📄 正在抓取官网正文…`）；
- 若当前模型不支持原生 `tools` 或返回格式异常，能优雅降级为纯文本回答并记录警告。

### 二、工具清单
1. **自动执行的只读/查询工具**：
   - `search_intel(query, provider?, time_window_days?)`：即时调用已启用的情报源进行联网检索，返回 Top 6 结果（带标题、摘要、链接、时间）；
   - `fetch_webpage(url)`：读取指定网页正文；
   - `deep_dive_with_zhihu(item_id, question)`：当用户明确要深挖或需要知乎社区深度解读且知乎直答未超当日 100 次额度时调用（优先读 `deep_dives` 缓存，回答须标注“引用自知乎直答”）；
   - `query_watchlist(keyword?, state?, priority?)`：查询本地竞赛/节点时刻表清单；
   - `get_brief_detail(brief_id?)`：按需读取当前或指定简报的完整条目。
2. **生成可视化确认卡片的状态变更工具（严禁黑盒静默改库）**：
   - `propose_task_change(action: "create"|"update", task_id?, draft)`：在气泡下渲染可编辑的任务草稿卡，点「确认生效」才落库；
   - `propose_preference_update(scope: "global"|"task", task_id?, rule_text, direction: "prefer"|"avoid", reason)`：生成品味记忆确认卡；
   - `propose_profile_update(patch_summary, updated_profile)`：生成个人画像更新确认卡；
   - `propose_watchlist_triage(updates: [{ item_id, priority, reason }])`：生成竞赛清单批量调级确认卡；
   - `control_task(task_id, action: "run_now"|"pause"|"resume")`：执行或切换任务状态（立即执行或暂停/恢复并反馈结果）。

### 三、前端确认卡片统一渲染
- 在 `ChatPanel.tsx` 中统一渲染上述确认卡（任务草稿卡、偏好提案卡、画像更新卡、竞赛调级卡），每张卡都支持「确认生效 / 放弃」，确认后立刻刷新对应侧栏和主视图状态。

完成后运行 `cargo test --lib` 和 `npm run build` 验证，并用 4 句自然语言实测：临时搜一个新主题、深挖当前第 1 条、把某任务暂停、吐槽简报生成偏好确认卡。
```

* **📸 作业留痕建议**：截取 3 个最具说服力的 Tool Calling 实战对话图（即时联网搜索展开步骤、一句话吐槽弹出任务级偏好确认卡、一句话筛选竞赛清单弹出调级确认卡）。
* **Git Tag 建议**：`git tag v1.7-p2-tool-calling`

---

## 阶段 P3：个人画像、任务级语义记忆与大作业终验

> **本阶段目标**：把“越用越懂你”彻底打通，并完成离线示例、调度日志与全量验收交付。

### Prompt 3.1｜全局个人画像 + 任务级自然语言品味记忆（废弃 8 分类硬编码）

```markdown
请重构现有的反馈与偏好系统（`src-tauri/src/preferences.rs`、`src-tauri/src/lib.rs`、`src-tauri/src/llm.rs`、`src-tauri/src/runner.rs` 与 `MemoryView.tsx`），引入「全局个人画像」与「任务级自然语言品味记忆」，彻底废弃 v1 强行归类到 8 个固定词且全局串味的硬编码设计。先说明数据库迁移和 Prompt 注入点再实现。

### 一、全局个人画像（User Profile）
- 在 `settings` 表（或新建 `user_profile` 表）持久化结构化画像：
  - `identity`（身份与专业背景，如“大三计算机专业学生”）
  - `interests`（核心长期关注方向）
  - `readingStyle`（期望深度与简报风格：如“偏重技术原理、基准数据与一手来源，少看情绪化口水文”）
  - `redlines`（全局禁区，如“培训机构软广、标题党”）
- 前端「个人画像与记忆」页顶部提供清爽表单直接编辑保存，并提示也可在右侧对话中让 AI 更新；
- 接入两处核心消费方：① P1.3 的竞赛清单导入预分级；② P1.2 的日报检索规划与撰稿。

### 二、任务级自然语言品味记忆（废弃 8 分类硬编码）
1. **数据库迁移**：给 `preferences` 表增量添加 `task_id INTEGER NULL`（`NULL` 表示全局偏好，非空表示仅作用于特定任务）与 `rule_text TEXT`（人话品味规则，如“优先保留开源模型权重发布与评测，降低政府通稿优先级”），并完善 `evidence` JSON 结构为数组：`[{ itemId, title, action, comment, createdAt }]`。
2. **零阻塞乐观反馈体验**：
   - 前端点击简报条目上的「有用 / 不感兴趣」后，**立即在按钮上显示已选高亮状态**并毫秒级写入 `feedbacks` 表（不再同步卡 3 秒等 LLM）；
   - 当同一任务内累计满 2 条未聚合反馈、或用户提交短评时，由后台异步调用 DeepSeek（结合这几条的标题、摘要与用户短评）提炼出 1 条精准的**任务级自然语言品味建议**（不再强制映射到 8 个固定词），通过事件 `preference://proposed` 在顶部浮出轻量确认条，确认后生效。
3. **记忆页可视化与完整溯源**：
   - 按「全局偏好」与「按任务分组」清晰展示生效中 / 待确认 / 已撤销的规则；
   - 每条记忆支持**点击展开溯源依据**（显示具体是在哪天、对哪几条情报点了赞/踩或写了什么短评）、支持直接编辑规则文案、暂停或撤销（撤销时提示仅影响后续执行）。
4. **真正反哺 Agent 策略**：
   - 将生效的 `UserProfile` + 当前任务的 `active_preferences` 正式注入 `runner.rs` 的：
     - Step 1 查询规划 Prompt；
     - Step 5 LLM 批量语义过滤与重排 Prompt；
     - Step 6 简报撰稿 Prompt。
   - 保留 30 天衰减权重用于旧偏好降权提示，用户显式编辑/置顶的规则永不衰减。

完成后运行 `cargo test --lib` 和 `npm run build` 验证。
```

* **📸 作业留痕建议**：截下「个人画像」页、点击赞/踩瞬间高亮不卡顿、生成的自然语言任务级偏好确认卡、记忆页展开具体溯源条目，以及启用偏好前后同一任务简报结果变化的对比图！
* **Git Tag 建议**：`git tag v1.8-p3-profile-memory`

---

### Prompt 3.2｜调度与运行日志视图、离线示例模式与最终验收打磨

```markdown
这是 v2 交付前的收尾打磨阶段，目标是让软件既适合自己长期日常使用，也能在大作业答辩/教师核验时零翻车稳定演示。

1. **「调度与运行日志」视图（`src/views/ScheduleView.tsx`）**
   - 展示所有日报任务与时刻表清单的调度状态：启用/暂停开关、上次执行时间与结果（成功/部分成功/失败及报错详情）、下次预计执行时间、一键立即执行；
   - 展示最近 30 条 `runs` 执行日志（抓取数、入选数、过滤数、缺失信源、耗时）；
   - 提供「测试模式：2 分钟后触发定时执行」的便捷按钮，方便验收 AC-12（定时提醒与点击跳转）。

2. **离线示例情报模式（保障断网演示不翻车）**
   - 当用户本地尚无任何简报和清单，或点击「加载演示示例」时，可一键载入一份清晰标注「示例数据（离线演示）」的体验包：包含 1 份高质量 AI 模型动向示例日报 + 1 份包含 6 项不同状态（紧急截止/临近加密/远期休眠/已锁定）的示例高校竞赛时刻表；
   - 明确与真实抓取数据隔离，提供一键「清除示例数据」按钮。

3. **安全自查与文档同步**
   - 全面检查日志输出（`logging.rs`）、导出内容（`export.ts`）和前端状态，确保任何 API Key（DeepSeek / 知乎 / Tavily / Exa）绝不以明文出现在日志、界面、截图或导出文件中；
   - 同步更新 `.env.example`（列出所有可选环境变量示例，无真实值）和 `README.md`（写清项目用途、v2 核心双引擎特性、运行环境、安装启动、配置方式、打包方法与注意事项）；
   - 运行 `cargo test --lib`、`npm run build` 和 `npm run tauri build`，确保 Windows 安装包顺利打出。
```

* **📸 作业留痕建议**：按《InteBuddy v2 需求与功能分析规格书》第八节的验收清单，逐条截图编号，最后打终版标签 `git tag v2.0-final` 并推送 Gitee，检查仓库公开/教师访问权限。
