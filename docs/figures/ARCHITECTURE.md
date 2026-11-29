# InteBuddy 系统架构与核心流程图集（Mermaid 版）

> 本文档收录 InteBuddy 的 **6 组核心 Mermaid 架构与流程图**（纯白背景适配 GitHub / Gitee），并与同目录下的高分辨率矢量图（`fig1`–`fig4` `.svg` / `.png`）对应。

---

## 01 · 系统总体分层架构图

```mermaid
%%{init: {'theme': 'base', 'themeVariables': {'background': '#FFFFFF', 'primaryColor': '#FFFFFF', 'primaryTextColor': '#1F1F1F', 'primaryBorderColor': '#C8C8C2', 'lineColor': '#52524E', 'clusterBkg': '#FFFFFF', 'clusterBorder': '#D4D4CE', 'edgeLabelBackground': '#FFFFFF'}}}%%
flowchart TB
    classDef layer fill:#FFFFFF,stroke:#D4D4CE,stroke-width:1px,color:#2E2E2E
    classDef node fill:#FFFFFF,stroke:#C8C8C2,stroke-width:1px,color:#1F1F1F
    classDef core fill:#FFFFFF,stroke:#2E2E2E,stroke-width:2px,color:#1F1F1F
    classDef accent fill:#FFFFFF,stroke:#64748B,stroke-width:1.5px,color:#1E293B

    subgraph UI["交互展示层 · React 19 + TypeScript"]
        direction LR
        U1["今日总览与\n简报工作区"]:::node
        U2["通用时刻表\n追踪视图"]:::node
        U3["Copilot 侧栏\n与确认提案卡"]:::node
        U4["情报库 · 记忆页\n调度中心 · 设置"]:::node
    end

    subgraph IPC["桌面桥接层 · Tauri v2 IPC"]
        direction LR
        E1["Invoke\n命令调用通道"]:::accent
        E2["实时事件流\nrun / chat / watchlist"]:::accent
    end

    subgraph CORE["Rust 核心编排与守护层 · src-tauri"]
        direction LR
        C1["情报 Agent\n多阶段执行引擎"]:::core
        C2["时刻表状态机\n与批量摸底"]:::core
        C3["Copilot ReAct\n工具编排引擎"]:::core
        C4["网络优先\n后台调度器"]:::node
        C5["系统托盘 · 自启动\n原生弹窗通知"]:::node
    end

    subgraph INFRA["模型、工具与治理层"]
        direction LR
        I1["多 LLM 供应商\n优先级故障转移"]:::node
        I2["三级配额账本\n日 / 月 / 单任务"]:::node
        I3["网页正文精读\n与多格式附件解析"]:::node
        I4["品味提炼与\n防茧房画像引擎"]:::node
    end

    subgraph DATA["多源采集与本地存储层"]
        direction LR
        D1["6 路情报源\n统一适配器"]:::accent
        D2["本地 SQLite\nintebuddy.db"]:::accent
    end

    UI --> IPC --> CORE
    CORE --> INFRA
    INFRA --> DATA
    CORE --> D2

    class UI,IPC,CORE,INFRA,DATA layer
```

---

## 02 · 产品功能全景图

```mermaid
%%{init: {'theme': 'base', 'themeVariables': {'background': '#FFFFFF', 'primaryColor': '#FFFFFF', 'primaryTextColor': '#1F1F1F', 'primaryBorderColor': '#C8C8C2', 'lineColor': '#52524E', 'edgeLabelBackground': '#FFFFFF'}}}%%
flowchart LR
    classDef root fill:#FFFFFF,stroke:#2E2E2E,stroke-width:2.2px,color:#1F1F1F
    classDef pillar fill:#FFFFFF,stroke:#52524E,stroke-width:1.5px,color:#1F1F1F
    classDef leaf fill:#FFFFFF,stroke:#D4D4CE,stroke-width:1px,color:#37352F

    ROOT["InteBuddy\n个人情报整合 Agent"]:::root

    P1["1. 情报监控与\n深度简报"]:::pillar
    P2["2. 通用时刻表\n事件追踪"]:::pillar
    P3["3. Copilot\n对话协同助手"]:::pillar
    P4["4. 记忆与品味\n持续进化"]:::pillar

    ROOT --> P1
    ROOT --> P2
    ROOT --> P3
    ROOT --> P4

    P1 --> F11["多源聚合\n今日总览与历史期数"]:::leaf
    P1 --> F12["实时 Agent 轨迹\n支持历史期数回放"]:::leaf
    P1 --> F13["全链路随时中止\n过滤恢复与 MD/长图导出"]:::leaf

    P2 --> F21["多格式一键导入\nExcel/CSV/PDF/图片"]:::leaf
    P2 --> F22["重点与常规分级\n周期事件跨年结转"]:::leaf
    P2 --> F23["自动绑定 RSS\n后台两批摸底与提醒"]:::leaf

    P3 --> F31["ReAct 流式推理\n多工具自主检索"]:::leaf
    P3 --> F32["阅读上下文胶囊\n简报/条目/划词/清单"]:::leaf
    P3 --> F33["结构化确认提案卡\n任务/偏好/画像/RSS"]:::leaf

    P4 --> F41["结构化个人画像\n均衡防茧房模式"]:::leaf
    P4 --> F42["赞踩与划词批注\n异步提炼品味规则"]:::leaf
    P4 --> F43["全局与任务级偏好\n严格隔离不串味"]:::leaf
```

---

## 03 · 情报 Agent 闭环执行流程图

```mermaid
%%{init: {'theme': 'base', 'themeVariables': {'background': '#FFFFFF', 'primaryColor': '#FFFFFF', 'primaryTextColor': '#1F1F1F', 'primaryBorderColor': '#C8C8C2', 'lineColor': '#52524E', 'edgeLabelBackground': '#FFFFFF'}}}%%
flowchart TD
    classDef start fill:#FFFFFF,stroke:#2E2E2E,stroke-width:2.2px,color:#1F1F1F
    classDef step fill:#FFFFFF,stroke:#C8C8C2,stroke-width:1px,color:#1F1F1F
    classDef llm fill:#FFFFFF,stroke:#475569,stroke-width:1.6px,color:#1E293B
    classDef decision fill:#FFFFFF,stroke:#D97706,stroke-width:1.6px,color:#78350F
    classDef guard fill:#FFFFFF,stroke:#78716C,stroke-dasharray: 4 2,color:#44403C
    classDef done fill:#FFFFFF,stroke:#059669,stroke-width:2px,color:#065F46

    S0(["触发执行\n手动 / 定时 / 托盘"]):::start
    S1["Step 0 · 配额守门\nRSS 按主题筛至 12 路"]:::step
    S2["Step 1 · 策略规划 Planner\n近期防重 + 极性偏好拆词"]:::llm
    S3["Step 2 · 首轮多源并发检索\n失败自动回收配额占座"]:::step
    S4["Step 3 · 30天去重与硬过滤\n近重复聚类 + 均衡抽 24 条"]:::step
    S5["Step 4 · Map-Reduce 语义审校\n2 批初审 -> 全局终审诊断"]:::llm
    D1{"存在缺口?\n不足6条 / 缺维度\n社区需溯源一手"}:::decision

    R1["Step 5 · 反思模型 Reflect\n生成补搜查询策略"]:::llm
    R2["Round 2 补搜\n放宽时间窗 + 增量聚类"]:::step
    R3["定稿终审 Rerank Final\n合并首轮与补搜候选"]:::llm

    S6["Step 6 · 重点原文精读\n最多 5 篇 + Google 解包"]:::step
    S7["Step 7 · Map-Reduce 撰稿\n2 批并行 -> 总编汇总"]:::llm
    S8["Step 8 · 代码级防漏校对\n去幻觉 ID + 100% 覆盖"]:::step
    S9(["落库 briefs 与 trace_json\n发送系统弹窗通知"]):::done

    G1["全链路横切护栏\nrun://progress 实时轨迹\ntokio::select! 随时中止"]:::guard

    S0 --> S1 --> S2 --> S3 --> S4 --> S5 --> D1
    D1 -- "是 (最多1轮)" --> R1 --> R2 --> R3 --> S6
    D1 -- "否 / 已覆盖" --> S6
    S6 --> S7 --> S8 --> S9

    G1 -. "实时推送" .- S2
    G1 -. "abort_all 中止" .- S3
    G1 -. "流式进度" .- S5
    G1 -. "保留中断轨迹" .- S7
```

---

## 04 · 多源情报获取与配额治理图

```mermaid
%%{init: {'theme': 'base', 'themeVariables': {'background': '#FFFFFF', 'primaryColor': '#FFFFFF', 'primaryTextColor': '#1F1F1F', 'primaryBorderColor': '#C8C8C2', 'lineColor': '#52524E', 'clusterBkg': '#FFFFFF', 'clusterBorder': '#D4D4CE', 'edgeLabelBackground': '#FFFFFF'}}}%%
flowchart LR
    classDef group fill:#FFFFFF,stroke:#D4D4CE,stroke-width:1px,color:#2E2E2E
    classDef hub fill:#FFFFFF,stroke:#2E2E2E,stroke-width:2.2px,color:#1F1F1F
    classDef gate fill:#FFFFFF,stroke:#D97706,stroke-width:1.6px,color:#78350F
    classDef src fill:#FFFFFF,stroke:#C8C8C2,stroke-width:1px,color:#1F1F1F
    classDef opt fill:#FFFFFF,stroke:#475569,stroke-width:1.5px,color:#1E293B
    classDef out fill:#FFFFFF,stroke:#059669,stroke-width:1.8px,color:#065F46

    REQ["检索调度入口\n任务 / 时刻表 / Copilot"]:::hub
    QUOTA{"三级配额账本\n日上限 / 月上限\n单任务上限"}:::gate

    REQ --> QUOTA

    subgraph METERED["计费与密钥信源"]
        direction TB
        M1["Bright Data SERP\n日报 news / 时刻表 web"]:::src
        M2["知乎全网 / 站内\n中文深度观点与讨论"]:::src
    end

    subgraph FREE["零密钥开放信源"]
        direction TB
        F1["Google News RSS\n中英路由 + 原站解包"]:::src
        F2["arXiv 学术论文\n英文专道 + 通用源排重"]:::src
        F3["RSS / Atom 订阅\n五分类预置 + 自定义"]:::src
    end

    subgraph RSSOPT["RSS 智能治理"]
        direction TB
        O1["情报任务筛选\n主题打分 + 自定义优先\n上限 12 路"]:::opt
        O2["时刻表共享缓存\n清单级绑定 RSS\n批内预拉免重复"]:::opt
    end

    QUOTA -- "放行占座" --> M1
    QUOTA -- "放行占座" --> M2
    QUOTA -- "免配额" --> F1
    QUOTA -- "免配额" --> F2
    QUOTA -- "免配额" --> F3

    F3 --> O1
    F3 --> O2

    LEDGER["配额与容错回写\n成功记账 +1 · 失败回收占座\n超额温和切换其余可用源"]:::out

    M1 --> LEDGER
    M2 --> LEDGER
    F1 --> LEDGER
    F2 --> LEDGER
    O1 --> LEDGER
    O2 --> LEDGER

    class METERED,FREE,RSSOPT group
```

---

## 05 · 人机协同与记忆进化闭环图

```mermaid
%%{init: {'theme': 'base', 'themeVariables': {'background': '#FFFFFF', 'primaryColor': '#FFFFFF', 'primaryTextColor': '#1F1F1F', 'primaryBorderColor': '#2E2E2E', 'lineColor': '#52524E', 'actorBkg': '#FFFFFF', 'actorBorder': '#2E2E2E', 'actorTextColor': '#1F1F1F', 'actorLineColor': '#B8B8B2', 'signalColor': '#2E2E2E', 'signalTextColor': '#1F1F1F', 'noteBkgColor': '#FFFFFF', 'noteBorderColor': '#B8B8B2', 'noteTextColor': '#1F1F1F', 'labelBoxBkgColor': '#FFFFFF', 'labelBoxBorderColor': '#C8C8C2', 'labelTextColor': '#1F1F1F', 'loopTextColor': '#1F1F1F'}}}%%
sequenceDiagram
    autonumber
    actor User as 用户
    participant UI as 前端工作区 / 侧栏
    participant Agent as Rust Copilot / 提炼器
    participant Tools as 本地工具集
    participant DB as 本地 SQLite

    rect rgb(255, 255, 255)
        note right of User: 场景 A · 对话式协同 (人类确认闭环)
        User->>UI: 发消息或拖入文档\n(附带上下文胶囊)
        UI->>Agent: stream_chat_turn\n流式对话请求
        loop ReAct 工具循环
            Agent->>Tools: 检索 / 读网页\n发现 RSS / 解析附件
            Tools-->>Agent: 返回结构化事实
            Agent-->>UI: 推送 chat://step\n与 chat://delta
        end
        Agent-->>UI: 生成结论与确认提案卡\n(任务/偏好/画像/RSS)
        User->>UI: 卡片内微调并点击确认
        UI->>DB: 落库生效并回写状态
    end

    rect rgb(255, 255, 255)
        note right of User: 场景 B · 阅读反馈驱动品味进化
        User->>UI: 赞/踩条目或划词批注
        UI->>DB: 毫秒级落库 + 乐观高亮
        DB-->>Agent: 后台异步提炼品味规则
        Agent-->>UI: 推送顶部轻量建议条\npreference://proposed
        User->>UI: 选择启用 / 编辑 / 暂不
        UI->>DB: 写入全局或任务级偏好\n(下次执行自动生效)
    end
```

---

## 06 · 通用时刻表状态机与网络优先后台守护机制

### 6A · 通用时刻表条目生命周期状态机

```mermaid
%%{init: {'theme': 'base', 'themeVariables': {'background': '#FFFFFF', 'primaryColor': '#FFFFFF', 'primaryTextColor': '#1F1F1F', 'primaryBorderColor': '#52524E', 'lineColor': '#52524E', 'secondaryColor': '#FFFFFF', 'tertiaryColor': '#FFFFFF', 'edgeLabelBackground': '#FFFFFF'}}}%%
stateDiagram-v2
    [*] --> 待摸底: 导入并绑定 RSS
    待摸底 --> 未发布: 自动跑两批摸底\n暂无今年日期
    待摸底 --> 开放中: 命中明确时间
    待摸底 --> 即将截止: 已进入提醒窗

    未发布 --> 开放中: 定期复查命中
    开放中 --> 即将截止: 距截止 <= 14 天\n阶梯提醒 14/7/3/1d
    即将截止 --> 已结束: 超过截止日

    已结束 --> 下一周期: 周期事件\n自动跨年结转
    下一周期 --> 未发布: 新周期跟踪
    已结束 --> [*]: 一次性事件归档
```

### 6B · 桌面常驻与网络优先后台守护调度流程

```mermaid
%%{init: {'theme': 'base', 'themeVariables': {'background': '#FFFFFF', 'primaryColor': '#FFFFFF', 'primaryTextColor': '#1F1F1F', 'primaryBorderColor': '#C8C8C2', 'lineColor': '#52524E', 'edgeLabelBackground': '#FFFFFF'}}}%%
flowchart TD
    classDef boot fill:#FFFFFF,stroke:#2E2E2E,stroke-width:2.2px,color:#1F1F1F
    classDef step fill:#FFFFFF,stroke:#C8C8C2,stroke-width:1px,color:#1F1F1F
    classDef check fill:#FFFFFF,stroke:#D97706,stroke-width:1.6px,color:#78350F
    classDef wait fill:#FFFFFF,stroke:#64748B,stroke-dasharray: 4 2,color:#334155
    classDef ok fill:#FFFFFF,stroke:#059669,stroke-width:1.8px,color:#065F46

    B0(["Windows 开机自启动\n--autostart"]):::boot
    B1["静默驻留系统托盘\n清理残留 running 记录"]:::step
    B2["双调度器轮询\n任务 30s / 时刻表 15m"]:::step
    C1{"有到期任务或\n到期时刻表项?"}:::check
    W0["空闲休眠\n零网络探测开销"]:::wait

    C2{"并发轻量探测网络\nMIUI / Baidu / CF\n(3~4s 超时)"}:::check
    W1["离线等待模式\n保留 next_run_at\n不触发 6h 退避"]:::wait
    W2["缩短复测间隔\n任务 10s / 时刻表 30s"]:::wait

    R1["立即补执行到期任务\n实时推送页面与侧栏进度"]:::ok
    C3{"执行中途\n是否断网?"}:::check
    R2["更新下次触发时间\n发系统原生弹窗通知"]:::ok

    B0 --> B1 --> B2 --> C1
    C1 -- "否" --> W0 --> C1
    C1 -- "是" --> C2
    C2 -- "未连通" --> W1 --> W2 --> C2
    C2 -- "已连通" --> R1 --> C3
    C3 -- "是 (保留计划)" --> W1
    C3 -- "否 (完成)" --> R2 --> C1
```
