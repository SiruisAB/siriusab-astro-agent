# 系统架构

## 整体分层

Astro Agent 采用“**本机 Python 推理/工具引擎 + Rust 原生主界面 + 轻量 Web 回退界面**”的局域回环架构：

1. **主前端（`native/`）**：基于 Rust `eframe` / `egui` 的原生桌面客户端（`Astro Agent.exe`），连接 `127.0.0.1:<port>` 的本地服务。按功能拆分为：
   - `native/src/main.rs`：主窗口与交互调度；
   - `native/src/prefs.rs`：窗口缩放、默认模式、`UiPreferences` 与时间/过滤辅助；
   - `native/src/chat_view.rs`：消息气泡、Markdown 渲染与指标明细；
   - `native/src/network.rs`：HTTP/WebSocket 通信与后端生命周期探针；
   - `native/src/panels/`：对话、设置、文件浏览、记忆/知识、实验记录、SSH 工作区面板；
   - `native/src/terminal.rs`：VT100/ANSI/CJK 终端仿真与选区复制。
2. **Web 回退前端（`workbench_ui/`）**：由 `workspace.py` 以静态资源托管于 `/ui/`，适合无桌面编译环境或浏览器临时访问：
   - `workbench_ui/app.js`：会话主控、流式对话与设置/终端调度；
   - `workbench_ui/skills_memory.js`：技能审阅、记忆版本与科研知识弹窗；
   - `workbench_ui/experiments.js`：实验基线记录与导出；
   - `workbench_ui/ssh.js`：浏览器侧 SSH/SFTP 视图。
3. **后端引擎与路由（根目录 + `workbench_routes/`）**：
   - `main.py`：四模式（`agent`/`research`/`code`/`chat`）LangChain/LangGraph 实例构建与对话流；
   - `attachments.py`：文本/图片/PDF/OOXML/压缩包解析与产物抓取；
   - `cli_repl.py`：`--repl` 终端命令行交互；
   - `workspace.py`：本地回环校验、任务执行锁、对话 WebSocket `/api/run`、服务契约与生命周期管理；
   - `workbench_routes/`：`ssh_routes.py`、`experiment_routes.py`、`memory_routes.py`。
4. **共享接口契约（`contracts/`）**：
   - `contracts/schemas.py`：Pydantic v2 模型，导出 `contracts/api_schema.json` 并通过 `GET /api/schema` 对外暴露，保障 Python 后端、Rust 客户端与 Web 端字段一致。

## 统一持久化层（`storage_base.py`）

- **SQLite 存储**（`ChatStore`, `TaskStore`, `KnowledgeStore`, `SkillStore`, `SubagentStore`, `ExperimentStore`）：统一继承 `SqliteStoreMixin` / `connect_sqlite`，强制开启 `PRAGMA journal_mode=WAL`、`PRAGMA synchronous=NORMAL`、`PRAGMA busy_timeout=5000`，降低跨线程并发锁冲突，并提供只读 `PRAGMA quick_check` 健康自检接口。
- **JSON / Config 写入**（`WorkbenchSettings`, `SshStore` 等）：统一通过 `atomic_write_text` / `atomic_write_json` 写入同目录临时文件并执行 `flush` + `os.fsync` + `os.replace` 原子替换，避免掉电或异常退出损坏配置文件。
