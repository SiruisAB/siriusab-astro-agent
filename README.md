# Astro Agent · 天文研究工作台

基于 LangChain / LangGraph 的桌面端天文研究与工程助手：支持 SIMBAD / arXiv / ADS / Astropy 天文查询与计算、四档模式切换（`agent` / `research` / `code` / `chat`）、多模型热切换、三层上下文归档、WindTerm 风格远程 SSH/SFTP、科研知识与实验追踪。

**主前端为 Rust 原生桌面工作台（`Astro Agent.exe` / `启动原生工作台.bat`）**，提供低延迟原生界面与高 DPI 自适应渲染；`workbench_ui/` 保留作为轻量 Web 回退端，两者共用同一本机 Python 后端与数据契约（`contracts/api_schema.json`）。

---

## 快速开始

### 1. 启动主工作台（Rust 原生桌面端，推荐）

```bat
Astro Agent.exe                :: 直接启动便携/桌面版（自动拉起或复用本机 Python 后端）
启动原生工作台.bat             :: 从源码运行或首次编译后启动 Rust 原生工作台
启动原生工作台.bat --test      :: 离线运行 Rust 端单元测试
启动原生工作台.bat --build-only:: 仅编译 Release 可执行文件
```

### 2. 轻量 Web 回退与命令行入口

```bat
启动.bat                       :: 打开 Web 回退界面（workspace.py --open，默认 127.0.0.1:8765）
启动.bat --port 8766           :: 指定工作台端口
启动.bat --no-warmup           :: 延迟加载任务引擎以加速冷启动
.\.conda\Scripts\python.exe main.py --repl     :: 命令行交互模式
.\.conda\Scripts\python.exe main.py --doctor   :: 运行环境与存储自检（端口/依赖/密钥权限/SQLite）
```

> 本地依赖环境位于 `.conda\`（Python 3.12）；Shell 工具统一调用 **PowerShell 7 (`pwsh`)**。

---

## 四种工作模式

| 模式 | 工具范围 | 典型用途 |
|---|---|---|
| `agent`（默认） | 全工具（需审批执行 Shell/写入） | 天体数据检索、脚本运行、通用多步任务 |
| `code` | 全工具（代码工程强化提示词） | 源码重构、调试与单元测试 |
| `research` | 文献/天体检索与归档（无 Shell） | 课题调研、创新性检索与验证路径设计 |
| `chat` | 深度思考与文献工具（支持多文件/PDF/图像附件） | 理论推导、概念辨析、论文阅读 |

四种模式的系统提示词均可在**设置**中修改，也可在对话输入栏查看或切换是否启用。

---

## 文档目录

- [系统架构与目录说明](docs/architecture.md) — Rust 主端、Web 回退端、后端模块拆分、持久化层与 API 契约
- [配置与模型档案](docs/configuration.md) — `.env` / `.workbench/settings.json`、多模型热切换、模式提示词、附件与 PDF 通道
- [远程终端与 SFTP（SSH）](docs/ssh.md) — OpenSSH Config 导入、JumpHost、凭据保管、TOFU 指纹核验与 SFTP 编辑
- [安全策略与审计](docs/security.md) — 审批模式、敏感路径隔离、命令审计日志（Audit Log）、只读子 Agent 与技能审阅
- [开发与发布指南](docs/development.md) — 运行测试、环境自检（`--doctor`）、CI 检查、构建与 Windows 便携包分发

---

## 核心工程结构

```text
astro-agent/
├── native/               # Rust (egui/eframe) 原生桌面工作台源码（主前端）
├── workbench_ui/         # 轻量 Web 回退前端（HTML/JS/CSS + 图标资源）
├── workbench_routes/     # 模块化 aiohttp HTTP/WebSocket 路由
├── contracts/            # 前后端共享 Pydantic Schema 与 api_schema.json
├── skills/               # 技能包与 _shared/ 公共运行库及科研/工程技能
├── tests/                # Python 单元测试与安全回归测试
├── docs/                 # 模块化工程文档
├── workspace.py          # 本地工作台 HTTP/WS 服务主入口
├── main.py               # 四模式 Agent 引擎核心
├── attachments.py        # 多模态附件、压缩包与 OOXML/PDF 处理
├── cli_repl.py           # 命令行交互与斜杠命令
├── storage_base.py       # 统一 SQLite WAL 连接与原子文件写入基类
├── audit_log.py          # 操作审计日志（Audit Log）与回滚提示
└── doctor.py             # 环境、连通性与存储健康自检
```

第三方开源组件声明见根目录 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)。
