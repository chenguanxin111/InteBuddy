# InteBuddy · 本地优先个人情报整合 Agent

InteBuddy 是一款面向研究生、开发者、研究者与信息高频追踪用户的 **Windows 本地个人情报整合与事件追踪桌面端 Agent**（基于 Tauri v2 + React + TypeScript + Rust + SQLite 构建）。

用户只需用自然语言描述关注方向或导入待追踪事件，InteBuddy 即可自动规划多源检索策略、并发采集异构情报、经去重聚类与语义审校生成结构化深度简报，并通过伴随式 Copilot、通用时刻表状态机与网络优先后台守护调度，持续演化个人阅读品味。

---

## 目录

- [一、系统架构与设计](#一系统架构与设计)
- [二、核心功能](#二核心功能)
- [三、技术栈与仓库结构](#三技术栈与仓库结构)
- [四、运行环境与依赖说明](#四运行环境与依赖说明)
- [五、安装、配置与启动](#五安装配置与启动)
- [六、数据库建表与初始化说明](#六数据库建表与初始化说明)
- [七、注意事项](#七注意事项)

---

## 一、系统架构与设计

> 完整技术架构与核心机制说明见：[docs/TECHNICAL_DESIGN.md](docs/TECHNICAL_DESIGN.md)  
> 全部 Mermaid 架构与流程图集见：[docs/figures/ARCHITECTURE.md](docs/figures/ARCHITECTURE.md)（同目录附 SVG / 300 DPI PNG 矢量与高清原图）。

### 1. 总体分层架构

采用 Tauri v2 前后端分离架构：前端基于 React 19 + TypeScript 提供交互工作台，Rust 核心层承担多阶段 Agent 编排、网络优先调度、配额治理与本地持久化，所有配置、密钥与个人记忆均保留在本机。

![图 1 InteBuddy 系统总体架构](docs/figures/fig1_system_architecture.png)

### 2. 多阶段情报 Agent 闭环流水线

区别于单次 Prompt 问答，InteBuddy 的情报执行引擎实现了完整的「配额守门与 RSS 筛选 → 策略规划 → 并发检索 → 去重聚类与均衡抽样 → Map-Reduce 语义审校与缺口诊断 → 条件触发 Round 2 反思补搜 → 重点原文精读 → 分批撰稿与代码级 100% 防漏校对」闭环，并通过 `run://progress` 实时暴露轨迹、支持 `tokio::select!` 全链路随时中止。

![图 2 多阶段情报 Agent 闭环架构](docs/figures/fig2_agent_pipeline.png)

### 3. 多源情报采集与三级配额治理

支持 **Bright Data SERP**（简报 `news` / 时刻表 `web` 双模式自动切换）、**Google News RSS**（中英文自动路由 + 离线/`batchexecute` 原站解包）、**arXiv**（英文学术专道）、**知乎全网/站内** 与 **RSS/Atom**（39 个五分类预置源 + 自定义源 + 任务主题智能筛选）。所有计费信源统一经过**日 / 月 / 单任务**三级配额账本管控，失败自动回收占座。

![图 3 多源情报采集与三级配额治理](docs/figures/fig3_multisource_quota.png)

### 4. 人机协同记忆进化与桌面守护机制

- **人机共治与防茧房记忆**：Copilot 通过 ReAct 工具循环给出结论后，统一生成结构化**确认提案卡**交由用户微调确认；阅读过程中的赞踩与划词批注在后台异步提炼为品味规则，按全局/任务级严格隔离，并默认开启均衡防茧房模式。
- **通用时刻表与网络优先调度**：支持竞赛、考试、招考、申报、发布、会议截稿等通用时间节点追踪，支持清单级 RSS 绑定、两批（10 条）自动摸底与周期跨年结转；后台调度检查并发网络连通性，网络畅通优先级高于任务触发时间，离线不推进计划、联网即刻补执行。

![图 4 人机记忆进化与桌面网络优先守护](docs/figures/fig4_copilot_memory_daemon.png)

---

## 二、核心功能

1. **多源情报监控与深度简报**
   - 自动生成多路差异化检索词并并发采集，30 天跨期去重 + 近重复事件归并。
   - **今日总览**聚合展示当日全部简报与临近截止提醒；单任务页支持历史期数切换、已过滤条目查看与人工恢复、Markdown 与长图导出。
2. **Agent 实时执行轨迹与全链路中止**
   - 手动、定时调度与托盘触发的任务均实时展示各阶段推理、子查询与精读耗时，并持久化至数据库供历史回放。
   - 支持在任意异步阶段手动点击中止，即时回收并发请求并保留中断前轨迹。
3. **通用时刻表事件追踪**
   - 支持文本粘贴及 Excel / CSV / PDF / 图片等多格式附件解析导入，按「重点关注 / 常规」统一追踪。
   - 自动绑定相关 RSS 源并共享批内预拉缓存，创建后后台自动执行两批摸底；支持 `待摸底 / 未发布 / 开放中 / 即将截止 / 已结束` 状态流转与周期事件跨年结转，并在 14/7/3/1 天触发阶梯提醒。
4. **伴随式 Copilot 对话协同**
   - 支持将当前简报、条目、划词片段或时刻表挂载为阅读上下文胶囊，在流式对话中自主调用检索、网页精读、RSS 发现工具。
   - 任务创建/修改、画像与偏好更新、RSS 批量订阅、重点分级均以**确认提案卡**形式由用户确认落库。
5. **个人画像与防茧房品味记忆**
   - 支持结构化个人画像与全局/任务级自然语言品味规则管理（置顶、暂停、编辑、撤销）。
6. **桌面常驻与网络优先守护**
   - 支持开机自启动（默认开启，带 `--autostart` 参数静默驻留托盘）、关闭窗口隐藏至托盘、启动清理异常中断残留记录。
   - 定时调度与时刻表核验在离线时保留触发计划、缩短复测间隔，待网络恢复连通后自动补跑并推送原生系统通知（支持静默时段与点击直达）。

---

## 三、技术栈与仓库结构

| 层级 | 技术选型 |
| --- | --- |
| 桌面容器 | Tauri v2（Tray Icon / Notification / Opener / Window State） |
| 前端界面 | React 19 + TypeScript + Vite + `pdfjs-dist` |
| 后端核心 | Rust（Tokio / Reqwest / Rusqlite / Quick-XML / Calamine / Serde） |
| 本地存储 | SQLite（WAL 模式，单机文件 `intebuddy.db`） |
| 模型服务 | 兼容 OpenAI Chat Completions 协议（如 DeepSeek API 等），支持多供应商故障转移 |

```text
AIwork/
├── src/                        # 前端 React + TypeScript 源码
│   ├── api/                    # Tauri IPC 调用封装与前端附件解析
│   ├── components/             # 侧边栏、对话面板、提案卡、执行轨迹面板等组件
│   ├── views/                  # 简报、时刻表、情报库、记忆、调度、设置六大视图
│   └── styles/                 # Notion 极简中性主题样式
├── src-tauri/                  # Rust 后端与 Tauri 配置
│   ├── src/
│   │   ├── agent/              # Planner / Rerank / Reflect / Copilot ReAct / Live Tracer
│   │   ├── providers/          # Bright Data / Google News / arXiv / 知乎 / RSS / 配额账本
│   │   ├── tools/              # 网页正文精读、附件解析、RSS 自动发现
│   │   ├── watchlist/          # 通用时刻表状态机、分批摸底、信息提取与存储
│   │   ├── schema.sql          # SQLite 完整建表脚本
│   │   └── db.rs / runner.rs / scheduler.rs / autostart.rs / tray.rs ...
│   ├── Cargo.toml / Cargo.lock
│   └── tauri.conf.json
├── docs/
│   ├── TECHNICAL_DESIGN.md     # 系统技术架构与核心机制文档
│   └── figures/                # 架构图集（Mermaid 文档 + SVG / PNG 原图）
├── scripts/                    # 独立信源连通性验证脚本
├── .env.example                # 环境变量配置示例（无真实密钥）
└── package.json
```

---

## 四、运行环境与依赖说明

### 运行与构建环境

- **操作系统**：Windows 10 / Windows 11（64 位）
- **桌面运行时**：Microsoft Edge WebView2 Runtime（Windows 11 默认内置）
- **前端构建环境**：Node.js 20 及以上、npm
- **Rust 工具链**：Rust stable（`x86_64-pc-windows-msvc`）及 Visual Studio MSVC C++ 生成工具

### 核心依赖说明

- **前端依赖**（见 `package.json`）：`react`、`react-dom`、`@tauri-apps/api`、`@tauri-apps/plugin-opener`、`@tauri-apps/plugin-window-state`、`pdfjs-dist`；开发依赖包含 `@tauri-apps/cli`、`vite`、`typescript`。
- **Rust 依赖**（见 `src-tauri/Cargo.toml`）：`tauri`（含 `tray-icon`）、`tauri-plugin-notification`、`tokio`、`reqwest`（`rustls-tls`）、`rusqlite`（`bundled`，内嵌 SQLite，无需本机额外安装数据库服务）、`quick-xml`、`calamine`、`serde` / `serde_json`、`chrono`、`winreg`。

---

## 五、安装、配置与启动

### 1. 安装依赖

```powershell
git clone https://gitee.com/chenguanxin/inte-buddy.git
cd inte-buddy
npm install
```

### 2. 配置模型与情报源密钥

本仓库**不包含任何真实 API 密钥**。你可以通过以下任一方式配置：

- **方式 A（推荐，应用内可视化配置）**：启动应用后进入「**设置 → 模型服务 / 情报源**」，填写兼容 OpenAI 格式的模型供应商（Base URL、Model、API Key，例如 DeepSeek API）及可选情报源密钥（知乎开放平台、Bright Data），配置将保存在本地 SQLite 中。
- **方式 B（环境变量文件）**：复制 `.env.example` 为 `.env.local`（已被 `.gitignore` 忽略），按注释填入所需密钥即可：

```powershell
Copy-Item .env.example .env.local
```

### 3. 直接安装或从源码启动

- **方式一：直接安装 Release（推荐终端用户）**
  前往仓库 **Releases** 页面下载对应版本的 Windows 安装包（如 `InteBuddy_0.1.0_x64-setup.exe` 或 `.msi`），双击安装即可使用，无需配置 Node.js / Rust 环境。
- **方式二：从源码构建运行（开发环境）**

```powershell
# 开发模式启动（热重载前端 + 编译启动 Rust 桌面端）
npm run tauri dev

# 仅执行前端类型检查与生产打包校验
npx tsc --noEmit
npm run build

# 打包 Windows 正式可执行程序与安装包（产出位于 src-tauri/target/release/bundle/）
npm run tauri build
```

---

## 六、数据库建表与初始化说明

InteBuddy **无需手动创建数据库或人工执行 SQL 脚本**：

1. Rust 依赖通过 `rusqlite`（`features = ["bundled"]`）内置了 SQLite 引擎；
2. 应用首次启动时，[src-tauri/src/db.rs](src-tauri/src/db.rs) 会在系统应用数据目录（Windows 下通常为 `%APPDATA%\com.intebuddy.desktop\intebuddy.db`）自动创建数据库文件；
3. 开启 `WAL` 日志模式与外键约束后，自动执行编译期嵌入的建表文件 [src-tauri/src/schema.sql](src-tauri/src/schema.sql)，完成初始化与幂等增量迁移，并同步写入预置多分类 RSS 订阅源及清理异常退出残留的 `running` 任务状态。

主要数据表包括：

| 数据表 | 用途 |
| --- | --- |
| `tasks` / `task_terms` / `topics` / `task_topics` | 情报监控任务规格、关键词、屏蔽词与关注维度 |
| `items` / `runs` / `run_items` | 抓取条目去重库、执行日志、`trace_json` 轨迹与过滤原因 |
| `briefs` / `brief_items` / `deep_dives` | 简报结构化正文、主题分组、条目关联与深度解读缓存 |
| `feedbacks` / `annotations` / `preferences` | 赞踩与划词批注记录、全局/任务级品味偏好规则 |
| `watchlists` / `watchlist_items` | 通用时刻表清单、绑定的 RSS 源与事件追踪状态机 |
| `chat_sessions` / `chat_messages` | Copilot 伴随对话历史、上下文标签与提案卡确认状态 |
| `rss_feeds` / `provider_usage` / `settings` | RSS 订阅源、信源日/月配额账本与系统设置（含画像与自启动） |

---

## 七、注意事项

1. **隐私与密钥安全**：所有个人画像、任务数据与 API 密钥均只保存在本地，不存在任何云端同步服务；请勿将 `.env.local` 或本机 `intebuddy.db` 上传至公开仓库。
2. **关闭窗口与托盘驻留**：点击主窗口右上角关闭按钮仅最小化至系统托盘以保持定时监控；如需完全退出，请右键系统托盘图标选择「退出」。
3. **系统通知与开机自启动**：开发调试模式（`tauri dev`）下系统通知借用终端宿主标识且不会把调试路径写入 Windows 注册表启动项；使用 `npm run tauri build` 生成 NSIS/MSI 安装包并安装后，即可显示 InteBuddy 原生应用弹窗通知并启用正式开机自启动。
