# InteBuddy

一款常驻 Windows 后台的个人情报整合 Agent。用户用自然语言描述关注点，InteBuddy 将其转为监控任务，
从知乎开放平台与 arXiv 拉取内容，经去重、过滤、排序后生成结构化简报，并根据用户反馈持续调整。

## 当前状态

项目处于方案设计阶段，尚未开始编码。

- 产品与技术方案：[InteBuddy_初版方案.md](./InteBuddy_%E5%88%9D%E7%89%88%E6%96%B9%E6%A1%88.md)

## 计划的技术栈

| 层 | 选型 |
| --- | --- |
| 桌面容器 | Tauri v2 |
| 前端 | React + TypeScript + Vite |
| 后端能力层 | Rust（tokio / reqwest / rusqlite / serde） |
| 本地存储 | SQLite |
| 模型服务 | DeepSeek API |
| 信源 | 知乎开放平台（站内搜索 / 全网搜索）、arXiv API |

## 运行环境（待补充）

- Windows 10 / 11，需安装 WebView2 运行时
- Node.js 与 npm
- Rust stable 工具链（x86_64-pc-windows-msvc）

## 安装与启动（待补充）

编码开始后在此补充。

## 注意事项

- 本项目不包含任何真实密钥。配置文件请参考 `.env.example`（待补充），填入自己的密钥后使用。
- 所有个人数据仅保存在本机。
