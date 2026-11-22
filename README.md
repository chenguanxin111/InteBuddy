# InteBuddy

一款常驻 Windows 后台的个人情报整合 Agent。用户用自然语言描述关注点，InteBuddy 将其转为监控任务，
从知乎开放平台与 arXiv 拉取内容，经去重、过滤、排序后生成结构化简报，并根据用户反馈持续调整。

## 当前状态

- M0（环境与空壳）已完成：Tauri 窗口、托盘常驻、窗口尺寸记忆、SQLite 初始化与文件日志。
- M1（单信源纵向打通）已完成：arXiv 检索、Atom 解析、条目规范化、入库与去重、列表展示。
- M2（任务解析与配置）已完成：对话式配置、新建/修改意图路由、任务草稿确认、侧栏任务状态、模型服务可配置。
- M3（双源检索与简报）已完成：知乎站内/全网 + arXiv 抓取、URL/标题去重、三层过滤、六维排序、结构化简报与降级输出。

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

## 运行环境

- Windows 10 / 11，需安装 WebView2 运行时（Windows 11 通常自带）
- Node.js 20 及以上与 npm
- Rust stable 工具链（x86_64-pc-windows-msvc）与 MSVC C++ 生成工具

## 安装与启动

```powershell
npm install
npm run tauri dev
```

打包安装程序：

```powershell
npm run tauri build
```

运行后关闭窗口不会退出程序，应用会驻留托盘；单击托盘图标可重新显示主界面，退出需使用托盘菜单。

## 数据位置

任务、条目与配置保存在本机应用数据目录（界面「运行状态」中会显示具体路径），不随仓库分发。

## 注意事项

- 本项目不包含任何真实密钥。配置文件请参考 `.env.example`（待补充），填入自己的密钥后使用。
- 所有个人数据仅保存在本机。
